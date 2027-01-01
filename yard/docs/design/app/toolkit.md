## Decisions

| Decision | Rejected, and why |
|---|---|
| One codebase for both platforms, on the Rune toolkit (`anomalyco/rune`) | SwiftUI: every build and check needs a Mac, and an agent cannot drive it to check its own work. Two front ends, one per platform: each screen is built and kept twice |
| The platform code is Rust too. A Swift shell around the app is the fallback for a platform call that cannot be reached from Rust | A Swift shell from the start: a second language and an Xcode project to keep in step with a toolkit that changes daily |
| The app is built screen by screen, the conversation core first. The owner starts using it once Home, a channel, a thread and a card draw what the running `yardd` holds | Building everything before any use: weeks on screens opened rarely, with no use to steer them |
| Installed directly from the Mac, signed for development. No store, no TestFlight | TestFlight: an upload for each build, and a store-signed build cannot use a passkey for a console that only the tailnet reaches (Sign-in) |
| Signs in with the console's passkey | A pairing scheme with a key per device: more to build, and needed only if the app is ever handed to someone through a store |
| A native notification names the role and nothing else, and has no buttons, unless it is encrypted (Notifications) | The thread's title or the message in it: the push service reads what a native notification says. Encrypting them to the device shows both |
| App tickets are normal priority and never queue ahead of other work | |

The Mac is the owner's main device: several threads in view, the keyboard, long replies.
The iPhone is for what needs the owner, short replies and notifications.
Both are built from the same parts, and each ticket covers both unless it says otherwise.

## What is fixed and what is not

The app draws what `console-api.md` describes.
A screen's layout is decided in that document and in the phone mock (`mocks/phone/index.html` and its `INVENTORY.md`); this one never restates it.
Where the document and the mock disagree, the document decides.
Where the app cannot do what the page does, the ticket says so and the difference is recorded here.

A change to what a screen shows is made in `console-api.md` and reaches both clients.
The app adds no endpoint of its own except the three under Server.

Nothing the app draws sits under the window's own controls.
On the Mac every screen starts below the band at the top of the window that holds its close, minimise and zoom buttons (the larger of the safe area's top and the room Rune reports for the controls, `Cx::chrome_insets` and `Cx::titlebar_inset`); the band is empty and drags the window.
The one exception is the full-size image screen, which covers the whole window with the window's controls over the image, as an image viewer does; its own controls and text sit below the band, clear of the controls' area (D-430-1, D-430-3).
On the iPhone the safe area alone decides.

## The toolkit

Rune has no release.
The app pins one commit of its `dev` branch, with the patch entries Rune's README lists at the same commit.
The 2026-12-31 move pins `f99fdb1c4e383c1b7ab2674b01d3658fdec36f57`; Rune's Rust version remains 1.99.1.
A bump of the pin is its own pull request.
It carries the changes the bump forces, such as a call Rune renamed, and no other change to the app.
The app opts into `App::release_surface_when_hidden` with a five-second delay; Rune handles the surface, and the option has an effect only on the Mac.
macOS can retain the last frame even after release, especially when the window goes soon after drawing (`app-footprint.md`, Hidden and minimised).

yard pins the Rust version the app pins, in `yard/rust-toolchain.toml` and `app/rust-toolchain.toml`.
A pin move that changes the version changes both files and carries the fixes yard needs on the new one.
A check (`yard/scripts/repo-checks.sh toolchain`) fails when the two files differ.

What Rune gives: windows, drawing, layout, text entry through the system keyboard, Markdown with code highlighting, a virtualised list, a split view and sidebar, a stack of screens with the back swipe from the screen's edge on iPhone (`NavigationStack`), menus, dialogs, notifications with their permission, presses and the icon's badge (`rune-notify`), the push address on iPhone (`App::on_remote_notification_token`), Keychain storage, incoming links, and a way to render a screen with no window and to replay input in a real one.
Once the pin reaches Rune's `7f79b8aab` (#627) it also gives a bottom sheet and swipe actions on a row (`Sheet`, `SwipeRow`), kit components that follow the device's text size (`Kit::with_text_scale`, fed by the system's setting on iPhone and the Mac), and a count on the Dock icon that stays after the last window closes (`rune::taskbar::set_app_badge`).
Dates and times in the device's zone are Rune's (`rune_core::time::LocalTime`).
The three pickers are Rune's (t-1106): the open panel on the Mac (`Tx::open_file`, `Tx::open_files`, from the `native-file-dialog` feature, shown as a sheet and never run modally, t-827), the photo library on iPhone (`Tx::pick_photos`) and the Files picker on iPhone (`Tx::pick_files`).

What it does not, and the app builds:

| Gap | Where it is built |
|---|---|
| The push address on the Mac | `platform` |
| Passkeys | `platform` |
| An HTTP client, and pictures loaded from the console (Rune's `ImageCache::url` fetches only on the web; the app fetches the bytes and calls `ImageCache::load`) | The client |
| Pull to refresh on iPhone | Home, channel, thread and Recent |

On each of those pages a pull 64 points past the top starts a read, in Ready, Loading or Down.
The gesture re-arms when the list returns to the top.
A pull replaces an outstanding timed read, but a second pull starts no read while the pulled read is out; Recent's Unread and Needs you filters use Home's combined read, and a pull on Recent refreshes that and Recent's own read.
It also replaces an outstanding Show older read: each load has a number, and only the newest answer can change the list or spinner.
A spinner at the top lasts until the pulled read lands or fails.
A failure keeps what the page showed and counts toward Down as any read does.
The usual timers stay unchanged.

A gap Rune should own is raised with Rune as an issue; Rune takes no pull requests.
An issue is public and goes out under the owner's name, so the role asks through `yard outside ask --from <role> --repo <owner/name> --login <login> --title <title> --text-file <file>`.
The owner sees the entire immutable draft and intended login first, with **Post it** and **Don't post**.
Only **Post it**, without an added qualification, authorizes yard to post the unchanged issue or comment once with the optional owner key and report its link in the thread; other replies reach the asking role without approving the draft.
Missing or rejected keys retain the manual link or text-to-paste handoff: the owner checks the login and posts it.
An uncertain outcome warns the owner to look before asking again and is never retried automatically.
The result starts the asking role.
For a comment use `--issue <n>` instead of `--title`.
The private `--why` never goes into the post (identities.md, Outside GitHub drafts).
A ticket that the gap blocks waits 48 hours from the issue's filing, held, since Rune most often ships a fix within a day; when the hold ends with no fix shipped, the ticket builds the app's own way around the gap.
When Rune ships what an issue asked for, the app takes Rune's and removes its own: the stack of screens was the first: the app built its own before Rune had one, then took Rune's `NavigationStack`.
Rejected: keeping the app's own stack beside Rune's, which leaves two back gestures to keep in step and a second stack no other Rune app tests.

The pin moves forward every day, and at once when a Rune issue the app raised is closed as shipped.
Design files each move as a small ticket, run with the pin-bump script `app/bump-rune.py`, that changes nothing but the pin and what the move breaks; a move that breaks more than the build parks with what broke instead of growing.
Each move goes first in the app merge train, so the app tickets in it take the move, not the other way round.
Rune merges hundreds of commits a day, so a move a week spans over a thousand, and its PR kept colliding with the app tickets merging around it: the 12-14 move was closed after 9 repairs.
Rejected: a move every week, which held each shipped Rune fix for up to a week and made each move large; and moving only when a feature is needed, which is how the pin fell 1,671 commits behind by 2026-12-12 while three of its gaps had shipped.

On iPhone the app takes its push address through Rune's hook and changes nothing of Rune's.
The Mac delivers the address only to the application's delegate, which is Rune's, and the app does not add methods to it (12-18): Rune is changing its Mac backend (#7638), and Rune issue #9619 asks for the same remote-notification hooks on macOS that iOS has.
The app calls the same hooks on both platforms.
The pin since t-943 (Rune PR 9663) carries them on the Mac, so the Mac's Notifications row turns on, asks and registers as the iPhone's does.
A pin that lost them would put the row back to "Push to this Mac waits on a Rune update", with no address sent from the Mac (`MAC_HOOKS`).

The app's own flags sit beside Rune's `--text-scale`; `app/src/flags.rs` reads them and leaves every other argument to Rune.
Arguments are read as OS strings, so a directory whose name is not UTF-8 is kept as it is.
`yard-app --data-dir <dir>` keeps the prefs, pictures and attached files under `<dir>` and never opens the default directory.
An empty `<dir>` (an unset shell variable) exits 2 with "--data-dir needs a directory" before anything is read or written; a relative `<dir>` is made absolute against the current directory once, at start.
It may read the signed-in session from the Keychain but writes no credential: a sign-in in such a copy lasts until it quits.
A copy started this way runs beside the owner's copy without touching it.
`yard-app --measure-state <hidden|minimised|scrolling>` starts as usual, waits for Home's first read, then puts its own window in that state and stays there.
It prints `yard-app: measuring <state>` to stderr only once the state is seen, so a script that starts measuring on that line does not sample early: `hidden` after Rune's visibility callback reports the window gone, `minimised` once `AppHandle::is_minimized` answers true (polled every 0.1 s), `scrolling` after the first glide is queued.
An unknown state, or either flag with no value, exits 2.
They exist so a job can measure the app (`app-footprint.md`, How to measure) with no key press and no Accessibility permission.

`--measure-app` enables the ordinary Mac app's submission-side timing run and requires `--data-dir`; without the flag it writes no timing lines.
It drives its scratch copy through screen opens and scrolling, and leaves a figure unmeasured when the necessary data or drawn callback is missing.
The runner, isolation, figures and limits are in `app-footprint.md`, Ordinary-app timing and repeatable footprint run.

A copy built with the `page-viewer` Cargo feature accepts `--show-page <file>` for one page, `--show-pages <folder>` for its JSON files in name order, or `--show-page-samples` for the bundled samples.
Only one source may be chosen; a missing or empty path is an error.
These flags open an inspection window instead of the normal app.
With none of them, or in an ordinary build without the feature, the app opens as before.
The samples make the viewer reachable on an iPhone test build without a file picker.
The check and drawing are in `pages.md`.

`hidden` is a whole-app hide, as Command-H is: Rune's `Tx::hide_app` runs `NSApplication hide:`, which hides every window of the app and makes the app inactive.
OPEN: a Command-H key press on the Mac is not measured; the next run of step 4 (t-826) takes it.
UNVERIFIED: whether Rune's timer wake-ups keep firing while the window is hidden or minimised; the hidden line does not depend on them, the minimised line does, and t-826 checks both on the Mac.

`scrolling` opens the listed channel with the most open threads, waits for its list to be laid out and its threads read, and glides it from its foot to its top and back every 5 seconds; a trip turns round only once every older page is read and the list is at its top.
When that list is no taller than its view, it tries the next channel, longest first.
When none is taller than its view, so no channel scrolls, it prints `yard-app: measuring scrolling: unavailable, no list scrolls` and exits 3 without measuring (D-763-2).
The live step-4 run is t-826's (D-763-1).
