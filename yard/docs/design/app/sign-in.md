## Writes during an update

The app implements console-api.md's update-refusal rule (t-2412): it keeps the submitted request, leaves its send control busy, and shows the updating line over the window until the write finishes.
More than one waiting write shares the line; finishing one does not hide it while another waits.
The waiting work runs off the UI thread, so the app stays usable, and navigating away does not send another copy.
A signed write asks for a fresh one-use challenge on each retry, since an update can outlast a challenge.

Closing the app stops the retry.
Reply and new-post drafts, attached files and question notes stay in the app's settings as before; submitted form values are kept there too until accepted.
Relaunching restores the text as a draft, not an automatic send.
A reply whose outcome is unknown still reads back before Send is offered.
If an answer no longer fits when the update ends, its ordinary refusal shows, with no more automatic attempts.
This adds no retry to the break-glass browser pages (D-2412-1).

## Sign-in

The app signs in with the passkey the console already holds.
Every read wants a reader, as on the page (`console-api.md`, "Every read wants a reader"): every request to the console carries the kept session's token, and a read that answers 401 `sign_in` opens the sheet below, as a write does.
A 403 `forbidden` opens none.

- The app asks `POST /auth/login/options`, has the device produce the assertion, and posts it as the page does.
  A signed write uses `POST /auth/challenge` the same way.
- `yardd` answers a sign-in from the app with a session token.
  The app keeps it in the Keychain and sends it as `Authorization: Bearer`.
  A request that carries one is not held to the `Origin` rule, which exists for browsers; every other rule on a write stands.
- A device lets an app use a passkey for a site only when the site names the app.
  `yardd` serves `/.well-known/apple-app-site-association`, listing the identifiers in `[console] app_ids`, a kept setting with no default.
- That file is normally fetched through the platform maker's servers, which cannot reach a console on a tailnet.
  The app's entitlement names the console's host with `?mode=developer`, which makes the device fetch it directly.
  Apple's documentation: "only apps that you sign with a development profile can use developer mode, and users must opt-in on any device they use."
  This is why the app is installed signed for development.
- The device must be on the tailnet to fetch that file and to sign in.
  A notification still arrives off it, since the push service is not on the tailnet.
- Both capabilities the app needs, push and associated domains, need a paid Apple developer membership; a free team has neither.
- Every write the app sends carries `Origin` set to the console's origin (the address the app was given), and the two sign-in requests carry no token, so they are held to the `Origin` rule: without it, a write with no session is answered 403 before `yardd` can say `sign_in`, and the sheet would never open.
  A write that carries a live session's token is not held to the rule.
  The app drops the token it holds for the console before signing in, since a token that is no longer a live session is refused on every request.
- A token is bound to the origin it was given by: the app sends it only on requests to that origin, so a console's token is never sent to another, whatever order a restore and an address change come in.
- The token is kept in the Keychain, which holds one credential per service, so each console has a service of its own, `dev.yard.app.session:<origin>`, with the origin as its account.
  Signing in to a second console leaves the first's token where it was.
  At launch, and when the address changes, the app sends the token kept for that origin, and none when there is none.
  If the Keychain refuses the token, sign-in has not worked: the sheet stays and says so, and the app holds no token that the Keychain does not.
- A write is sent through the sheet only on 401 `sign_in`.
  A 401 `assertion_required` or `challenge_required` is the console's refusal of that write, and shows as "Not sent: <the console's words>"; signing in again would not answer it.

### What each device does

- iPhone: developer mode for associated domains works for an app signed with a development profile, once switched on under Settings, Developer, Associated Domains Development.
- Mac: developer mode works the same way, and is switched on with `sudo swcutil developer-mode -e true`.
  That needs an administrator, so it is the owner's own act.
- Port: the entry names a host and no port, so the console is served on port 443 of its host (`tailscale serve`); the install script refuses a `console_host` with a port.
- The origin in the app's assertion is `https://<rp_id>`, with no port: Apple's platform ties the app to the domain, not to a page, so it never writes `[console] origin`'s port.
  `yardd` logs the origin of every assertion it checks, accepted or refused, as `(its origin: ...)`.
  `yardd` allows `https://<rp_id>` only when finishing a sign-in that asks for a token (`"token": true`) or an enrolment (`POST /auth/enrol`, whose client data holds the origin; its options request carries none), and only while `[console] app_ids` is set (D-790-1).
  Enrolment from that origin widens nothing that matters: it still needs a one-time code, which only `yard owner enroll` on the host makes or, once built, a signed-in device after a fresh passkey assertion (`identities.md` section 4), and the app's link to `rp_id` is already checked through its associated domain.
  While `app_ids` is empty an enrolment from `https://<rp_id>` is refused as before.
  A cookie sign-in, an enrolment that also signs in (`"sign_in": true`, not built), registration from the console's page and the step-up check stay held to `[console] origin` alone, and the sign-in's begin request stays under the `Origin` rule, so a page at `https://<rp_id>` gets no challenge to sign.

### The sign-in sheet

- It opens when a write or a read is answered 401 `sign_in`: no credential, or an expired session.
  A 403 `forbidden` (a token whose scope does not reach the read) opens no sheet.
  Title "Sign in to Yard", the line "Use your passkey to continue.", and the buttons "Sign in" and "Cancel", with "Enrol with a code" under them.
  That button is always offered: a device cannot know whether another device's passkey syncs to it, so one rule covers a device with no passkey and a device whose passkey is not among the others.
- "Sign in" asks `POST /auth/login/options` and then the device: the sign-in route above, which `console-api.md` (Sign in) gives.
  `POST /auth/challenge` is not used here: it is the signed write's route (Each signed write) and answers 401 `sign_in` to a request with no live session (`console-api.md`), so it cannot start one.
- The owner cancels the device's prompt: the sheet stays, with "Sign-in was cancelled."
- 409: "No passkey is registered for Yard yet.", and "Sign in" is not offered; "Enrol with a code" is.
- 503: "Yard cannot sign you in right now.
  Try again in a moment."
- No answer: "Cannot reach Yard.
  Check that this device is on the tailnet."
- Success: the sheet closes and the write that was refused is sent once more, by itself, once.
  If that is also refused, nothing is sent again and "Not sent: sign in to Yard first" shows.
- "Cancel": the sheet closes, the draft is kept, and "Not sent: sign in to Yard first" shows.
  That line shows in no other case.
- A sheet a read opened: success closes it and Home reads again; the other screens read again on their own schedule.
  "Cancel" closes it, and no read opens it again until the app comes back to the front or the address changes, so a read on Home's schedule does not ask every 10 seconds.
  At launch, Home's first reads wait for the kept session to be restored from the Keychain.
  A read refused while restoration is still in progress opens no sheet; Home reads again once restoration completes.
- A ticket's sessions and their search keep their own "Sign in" button (Sessions) and open no sheet by themselves.
  A sign-in still waiting on the device's prompt when the owner cancels is ended with the sheet: its answer, when it comes, changes nothing, and a sheet opened since is not closed by it.
- Each failure line is announced to VoiceOver when it appears.
  The sheet's buttons are reached by the keyboard on the Mac.

### When the console moved

The app's passkeys sign in only to the host its associated domain names, the console's host it was built for (Install).
An address kept from before a move names another host, and the app does not keep it without asking (D-1222-1).

- At launch, when the kept address's host differs from the built-in host, one notice shows over the screen the address opened: title "Console moved", the line "The console moved to <host>.
  Use the new address?", and the buttons "Use new address" and "Keep old address".
  The hosts are compared without case, and a port in the kept address is not part of its host.
- "Use new address" keeps `https://<host>` as the address, opens Home there and opens the sign-in sheet, since the kept token belongs to the old address.
- "Keep old address" closes the notice and keeps the address.
  The decline is not kept: the notice shows again at every launch while the two hosts differ, so the app never settles on an address its passkeys cannot sign in to.
- The installer writes the built-in host into the app's `Info.plist` as `YardConsoleHost`.
  A build without it, one run from Cargo, shows no notice, as does a first launch, which has no kept address and opens the address field.

### Enrol with a code

The app makes passkeys itself, so the console's enrol page is not needed to add one (D-790-1).
The sheet opens from the sign-in sheet's "Enrol with a code" and from Settings' "Add a device"; the owner runs `yard owner enroll` on the host first, and the sheet says so.

- Title "Enrol with a code", the line "On the yard host, run `yard owner enroll --label <name>`, then type the code it prints.", one field, "Code", and the buttons "Enrol" and "Cancel".
  There is no label field: the label comes from `--label` on the host.
- "Enrol" does what the enrol page (`yard/console/enrol.js`) does: `POST /auth/enrol/options` with the code, the device's create call with the answer's `publicKey`, then `POST /auth/enrol` with the code and the new credential (`console-api.md`, Enrol).
  Both carry `Origin` set to the console's origin; the device writes `https://<rp_id>` into the credential's client data, which `yardd` takes while `[console] app_ids` is set (above).
  "Enrol" does nothing while the field is empty.
- A failure shows on one line under the field, is announced to VoiceOver, and the field keeps its text:
  - 401, the code is unknown, used or expired (`yardd` does not say which): "That code is wrong, used or expired.
    Run yard owner enroll for a new one."
  - 400, the credential did not verify: "This device's passkey wasn't accepted.
    Try again."
    The code stays good.
  - The owner cancels the device's prompt: no line; the sheet stays as it was.
  - 503: "Yard can't enrol right now.
    Try again in a minute."
  - No answer: "Can't reach yard.
    Check this device is on the tailnet."
  - Any other refusal: "Not enrolled: <the console's words>".
- The lines name `yard owner enroll` without code marks: the sheet draws plain text.
- After a passkey is added, from the sign-in sheet: the enrol sheet closes and the sign-in sheet, hidden under it meanwhile, shows again with the line "Passkey added.
  Sign in with it."
  and "Sign in" offered.
  Enrolling does not sign in, so no second device prompt comes unasked: the owner presses "Sign in", and the refused write is then sent once, as after any sign-in.
- After a passkey is added, from Settings: the sheet closes and the passkey list is read again, so the new row shows at once.
- "Cancel" closes the sheet and returns to where it was opened, as it was.
  An enrolment still waiting on the device when the owner cancels changes nothing when it lands.

### Add a device

Designed in t-1784, not built.
Settings' "Add a device" will open this sheet in place of "Enrol with a code".
The rules are `identities.md` section 4, "Showing the QR code from a signed-in computer"; the route is `POST /api/passkeys/codes` (`console-api.md`, A code for another device).

- Title "Add a device", the line "Put the new device on the tailnet first.", one field, "Name", and the buttons "Continue" and "Cancel".
  "Continue" asks for the passkey; a cancelled prompt leaves the sheet as it was.
- Then the QR code, drawn by the app, with "Scan this with the new device's camera.", the address and the code as text, and the minutes left.
  When the code has run out the picture goes and "This code has run out."
  shows with "New code", which asks for the passkey again.
- When the new passkey is in the list, the sheet shows "Added: <label>" and "Done".
- "Enter a code on this device" stays under the buttons and opens "Enrol with a code".
- On Linux the row opens the web version in the browser, since the app cannot make the assertion.

### On Linux

Designed in t-1784, not built.
The app cannot use a passkey there, so "Sign in" opens the owner's browser at the console's `/approve` page, and the app is given its session token when the owner approves.
The steps, the times and what the page and the sheet show are in `identities.md` section 4, "Approving an app from the browser".
The sheet offers no "Enrol with a code" there: a passkey is added in the browser.
Where the app keeps the token is not decided here.

Rejected: opening the console's sign-in page inside the app.
A passkey prompt in an embedded page is the same check, with a web view added.
The browser page above is the owner's own browser, not one inside the app.

## Install

- A script builds the app, signs it and installs it: on the Mac into Applications, on the iPhone over the cable or the network.
  It reads one settings file outside the repository, `~/.config/yard/app/signing.toml` unless a flag or the environment names another: `team` and `bundle_id`, a `profile` path under `[mac]` and under `[iphone]` (read from the file's directory when not absolute), and optionally `identity`, `keychain`, `[iphone] device`, and a `notify_profile` under `[mac]` and under `[iphone]`, that platform's notification extension profile (Encrypted notifications).
  With no `notify_profile` for the platform, the app is installed without the extension and the script says notifications show the role-only line; one that is named but missing, for another team or identifier, or ended is refused before the build, as the app's are.
  The Mac's is also refused when it does not list this Mac (its provisioning UDID, from `system_profiler SPHardwareDataType`), as the iPhone's is for a phone it leaves out: macOS will not run the extension there.
  Before it builds it checks that each profile's identifier and team are the file's, and says which differs.
  `keychain` is a path, read from the file's directory when not absolute: it is passed to every `codesign --sign` call, the extension's and the app's, and the identity is looked up only there.
  While it signs, the script puts the keychain first in the user's search list, and afterwards restores the list it read, also when signing fails or SIGINT, SIGTERM or SIGHUP stops it: `codesign` does not find a keychain outside the list, and fails when a keychain ahead of it holds the same certificate.
  This lets an install run over a remote connection, which the login keychain refuses.
  With none set, the script neither reads nor writes the list.
- The console's host, `console_host`, goes into the app's associated domains, so it is the one host the app's passkeys sign in to.
  The script reads it from `[console] rp_id` in yard's config, named with `--yard-config <path>`; `console_host` at the top of the settings file is used only without it, and when both are given and differ the script refuses, naming both.
  With neither it refuses.
  The host is the `ts.net` name of the machine that runs yardd (`console-api.md`, Secure context), so moving yardd to another machine costs one rebuild of each app and one passkey enrolment on each device; a rebuilt app that kept the old address offers the new one at launch (Sign-in, When the console moved).
- Signing uses the owner's certificate and may stop on a Keychain prompt, so running the script is the owner's step until the owner says a role may.
  No lane signs.
- The script's first act is a preflight: the Rust targets for iOS and the simulator, the toolchain's version, and the settings file.
  It says what is missing and how to add it.
- The iPhone needs Developer Mode on and, under Developer in Settings, Associated Domains Development; the Mac needs its own developer mode for associated domains.
  The profile lasts a year.
  The app reads the profile inside its own bundle and shows the day it ends on its About sheet, and from 14 days before on Home as one line above the Needs you card that cannot be dismissed: "Profile ends in N days", then "Profile ended on" and the day.
  A build with no profile shows neither.
  About opens from "About Yard" in the Mac's menu and from the app's version at the foot of Settings.
  Rejected: the script writing the day into the build, a second source that goes stale; a warning that can be dismissed, for a day after which the app does not start.
- The first install on each device is an owner step: registering the device, the app identifier with push and associated domains, and the profile.
  It also registers the extension's app identifier, `<bundle_id>.notify` with no capabilities, once for both platforms, and makes a development profile for it on each, with the same certificate and that device: the iOS one named as `[iphone] notify_profile`, the macOS one as `[mac] notify_profile`.
