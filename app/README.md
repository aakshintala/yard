# The Yard app

A native client of the console for the Mac and the iPhone, in one Rust codebase on the Rune toolkit. The design is `yard/docs/design/app.md`; what each screen shows is `yard/docs/design/console-api.md`.

`app/` is a Cargo workspace of its own, so building `yardd` never builds Rune. It speaks JSON to `yardd` and shares no crate with it.

## Layout

| Path | What it holds |
|---|---|
| `Cargo.toml` | Rune pinned to one commit, with the `[patch.crates-io]` entries Rune's README lists at that commit. A bump of the pin is its own pull request |
| `rust-toolchain.toml` | The Rust version Rune names at that commit |
| `src/address.rs` | The address typed at the field, read down to its origin |
| `src/client.rs` | The `Fetch` seam every read goes through, the real HTTP client with its 10 second limit, and the list of reads |
| `src/client/<read>.rs` | One read each: its `get` and the fields the app draws (`direct.rs`, `nav.rs`, `needs_you.rs`, `search.rs`, `system.rs`, `thread.rs`, `ticket.rs`, `tickets.rs`, `topics.rs`), `ticket.rs` also holding Unpark and Move to a role,, `settings.rs`, which also holds the writes Settings makes, `picture.rs`, which reads a picture's bytes and sets or clears the owner's, `topics::start`, which starts a thread with a JSON `POST` (`Method::Json`), and `files.rs`, a file's fields, its bytes and its upload (`Fetch::upload`) |
| `src/pictures.rs` | Pictures: kept by hash in `pictures/` beside the settings, decoded to draw, and fitted before upload as the console fits them (1024 pixels a side, 512 KB) |
| `src/platform.rs`, `src/platform/` | Calls to Apple APIs: the one-image picker and the files picker, from the photo library or the Files picker on iPhone and the open panel on the Mac, opening a page in the browser, and the passkey prompt (`passkey.rs`); tests answer Rune's scripted dialog and a fake passkey (`fixtures::Passkeys`) |
| `src/time.rs` | Times in the device's zone |
| `src/profile.rs` | The development profile in the app's own bundle, and the day it ends |
| `src/ui.rs` | The About sheet, the list of screens, the choice of which to draw, and the stack of open ones on Rune's `NavigationStack`: `push` opens a screen over the one drawn, `back` returns to the one that opened it, and the edge swipe pops one. Under 900 points wide one screen is drawn; from 900, Home's left column, the main column and the rail for a thread (`open_place`, `open_thread`) |
| `src/ui/<screen>.rs` | One screen each: the address field, Home, Needs you, a channel or a role's page (`channel.rs`), Search, Settings and the screens its rows open (`section.rs`, `setting.rs`, `passkey.rs`, and `act.rs` for the stopping controls, which send nothing until Confirm), Your picture, System's "Answers recorded for you" with the confirm card (`system.rs`), and the stub that stands for a screen not built yet |
| `src/ui/ticket.rs`, `ticket_sheet.rs`, `ticket_link.rs` | The ticket page and its "No ticket t-<n>" page, the Unpark and Move to a role sheets, and the links a post's `t-<n>` becomes |
| `src/ui/cards.rs` | The cards a thread draws under a post: a question's options, a form card's fields and buttons, and a permission card, each with the writes that answer it |
| `src/ui/compose.rs` | The box at the foot of a channel: its `@` and `#` panel, the roles and channel it names, and where the thread it starts goes |
| `src/client/auth.rs` | Sign-in with the passkey, and the fresh assertion each signed write asks for |
| `src/ui/signin.rs` | The sign-in sheet, and the session token kept in the Keychain |
| `src/ui/attach.rs` | Files attached to a draft: kept in `attached/` beside the settings with the draft, uploaded on Send with progress on each chip, and where a drop goes |
| `src/ui/image.rs` | Files on a post: images in a wrapping row and at full size on a screen of their own, and a row for any other kind |
| `src/ui/mark.rs` | A role's mark, drawn from the console's `marks.json`, or its picture in a circle once loaded |
| `src/ui/mac.rs` | The Mac's own: the menu bar and its keys, the commands they run (next and previous thread, next that needs you, new thread, reply), the Needs you count on the Dock icon, read while the window is closed, and the window's kept size and place |
| `src/ui/thread/finder.rs` | Find in thread: the find bar, its field, the count and its Previous, Next and Close |
| `src/main.rs` | Starts the app |
| `src/fixtures.rs` | Tests only: a fake console serving the console's fixtures (`yard/console/fixtures/`), and the list of reads it serves |
| `src/fixtures/<read>.rs` | Tests only: one read's fixtures and the path it answers |
| `src/ui_tests.rs` | Every screen rendered with no window and compared with its kept drawing |
| `src/access_tests.rs` | Tests only: each screen's accessibility tree walked for unnamed controls, and the screen drawn at three text sizes, scrolled from top to foot at each, for clipped controls and texts |
| `src/access_walk.rs` | Tests only: the walk of an accessibility tree for a control with no name or no role, shared with `tests/text_scale.rs` |
| `tests/text_scale.rs` | The binary run with Rune's `--text-scale` flag at the same three sizes: the flag reaches the drawing, and the tree has no unnamed control |
| `screens/` | The kept drawings, one file per screen |
| `tests/fonts/` | Tests only: the monospace face the kept drawings measure code with, and its licence (SIL OFL 1.1). Not in the app's bundle |
| `run-mac.sh`, `run-ios.sh` | Build and open the app on the Mac or in the iPhone simulator |
| `install.py`, `signing.example.toml` | Build, sign and install the app on the Mac or an iPhone, from a settings file outside the repository |
| `tests/install.rs` | The install script's preflight, run with no Mac |
| `tests/ios_selectors.rs` | Every selector `src/platform/ios.rs` sends is declared in the iPhone SDK's headers; skips with no Xcode |
| `bump-rune.py`, `tests/bump_rune.rs` | The script that moves the Rune pin and writes the bump's report, and its tests, run with no network |

Calls to Apple APIs will go in `src/platform/`; everything else stays plain Rust and builds on Linux and on the Mac.

## Adding a screen or a read

Screens are built at once, each against fixtures (`yard/docs/design/app.md`, Tickets). Each adds one line to each shared file it touches, so two tickets do not collide:

- A screen: `src/ui/<screen>.rs` holds `pub struct <Screen>` and `pub fn view(&<Screen>, &Kit, back: bool, &Device) -> El`, where `back` is true when a screen is under it. Add `<Screen>: <screen>,` to `screens!` in `src/ui.rs`. Open it with `ui::push`; its Back button calls `ui::back`. Its kept drawings go in `screens/`, and its tests in a `#[cfg(test)] mod tests` in its own file, using the helpers `src/ui_tests.rs` shares (`runtime`, `until`, `compare` and the rest). The keys its drawing shows join `KEYS` in `drawing`, one line each.
- A screen that is not built yet: open `Screen::Stub(Stub::new("<its name>"))` in its place. It draws the name, "Not built yet" and Back, and no Back with nothing under it. Test the route, not the other screen; whichever of the two tickets merges second replaces the stub with the real screen.
- A read: `src/client/<read>.rs` holds `pub fn get(fetch, origin, …)` and its types; add `pub mod <read>;` to `src/client.rs`.
- Its fixture: `src/fixtures/<read>.rs` holds the fixtures from `yard/console/fixtures/` and `pub fn serve(path) -> Option<&str>`; add `<read>,` to `reads!` in `src/fixtures.rs`.

## Check

```sh
cd app
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

The tests open no window, so they run on any lane host and in CI.

## Check a screen

Each screen has a test in `src/ui_tests.rs` that renders it with no window, from the console's fixtures, and compares its drawing with the one kept in `screens/<name>.txt`. A drawing lists each of the app's keyed elements and each text, with its place and size in points and the colours rendered there: the one most common (the background) and the one furthest from it (the ink), so text drawn in its background's colour shows as a diff.

A drawing is the same file on the Mac and on Linux: the tests load no font from the machine. Sans text is Rune's bundled Inter, code is IBM Plex Mono from `tests/fonts/` (the app itself draws code in the system's monospace), and the scale and languages are fixed (`headless` in `src/ui_tests.rs`). A test that fails prints the first line that differs.

The same comparison walks the screen's accessibility tree and fails on a control with no name or no role (Rune writes roles in kebab-case, `text-input` and `check-box`; a control counts by its role or by a click action). It then draws the screen at three of the device's text sizes (the default, iPhone's largest before the accessibility sizes, and the largest the kit draws), scrolls each view that scrolls from its top to its foot in steps of most of its height, and at each step fails on:

- a control that runs past the window's sides or foot, or that its holder cuts at the top or foot;
- a text wider than its box where it may not wrap or truncate, or taller than its box (a lost line);
- a control's text cut short at a larger size that was whole at the default. A label cut at the default size is meant to be, so the default size sets what is allowed.

The app follows the device's text size through `Kit::with_text_scale`. At a larger size a label that truncated at the default wraps (`Fit` in `src/ui.rs`), a header grows with its Back button (`min_h`, not `h`), a row that cannot fit puts its parts on lines of their own, and Markdown breaks a link too long for the column (`wrap_anywhere`). `tests/text_scale.rs` runs the binary with `--text-scale` at the same three sizes, so a broken path from the flag to the drawing fails there.

When a change moves a screen on purpose, rewrite the kept drawings and read the diff before committing it:

```sh
UPDATE_SCREENS=1 cargo test
git diff screens/
```

To look at a screen as a picture, render it with no window (debug builds only). `RUNE_PREFS_DIR` keeps the run's settings apart from the app's own:

```sh
RUNE_PREFS_DIR="$(mktemp -d)" target/debug/yard-app --snap field.png --size 390x844 --scale 2
target/debug/yard-app --tree tree.json
```

## Run

On the Mac:

```sh
bash app/run-mac.sh
```

It builds, wraps the binary in `target/Yard.app`, signs it ad hoc for this Mac only, and opens it. `PROFILE=release` builds the release app, which starts much faster.

Pictures are served to a signed-in session only, and set or cleared by one. The app signs in with the passkey (`src/client/auth.rs`, `src/ui/signin.rs`; app.md, Sign-in) and keeps the session's token in the Keychain, sent as `Authorization: Bearer` on every request. A write answered 401 `sign_in` opens the sign-in sheet; with no session, pictures stay as marks.

In the iPhone simulator:

```sh
rustup target add aarch64-apple-ios-sim   # once, from app/
bash app/run-ios.sh
```

It builds for the simulator, wraps the binary in `target/ios/Yard.app`, and installs and launches it on a booted iPhone simulator, or the first available one. `UDID=<id>` picks one; `NO_GUI=1` leaves the Simulator window closed. Nothing can press a control in the simulator from a script.

The app asks for the console's address at first launch and keeps its origin. Settings live in `prefs.json` under `~/Library/Application Support/dev.yard.app`; delete the file to see the first launch again.

## Linux

Rune loads `libxkbcommon` and `libwayland-client` at run time and needs no headers to build. To open a window or run Rune's keyboard tests on Debian or Ubuntu:

```sh
apt-get install libxkbcommon0 libxkbcommon-x11-0 libwayland-client0 mesa-vulkan-drivers
```

## Install

`install.py` builds the app, signs it for development with the owner's certificate and profile, and installs it: on the Mac into `/Applications`, on an iPhone over the cable or the network.

```sh
python3 app/install.py mac       # or: iphone
python3 app/install.py iphone --check   # the preflight alone
```

It reads `~/.config/yard/app/signing.toml`, or the file `--settings` or `YARD_APP_SIGNING` names. `signing.example.toml` lists its keys; the script refuses a file that still holds any of its values. Its first act is a preflight: the settings file, that the profile is for the file's team and identifier and allows push and associated domains, the pinned Rust toolchain and, for the iPhone, the `aarch64-apple-ios` and `aarch64-apple-ios-sim` targets, and a certificate in the keychain that the profile allows. It lists everything missing at once, with how to add it.

Signing may stop on a Keychain prompt for the certificate's key, which the owner answers. The build writes the commit it was made from into the bundle's `Info.plist`; the About sheet shows it and the version, read from there, with the day the profile ends, which the app reads from the profile in its own bundle. From 14 days before that day Home shows a line saying so. A build with no profile (`run-mac.sh`, the simulator) shows neither.

A profile lasts a year. To renew it, make it again on the developer site, replace the file the settings name, and run the script again.

### First install

Each step names who does it. The owner's steps need the Apple account or a hand on the device.

1. Owner: a paid Apple developer membership. A free team has neither push nor associated domains. Its Team ID (developer.apple.com, Membership) is `team`.
2. Owner: an Apple Development certificate for this Mac, made in Xcode under Settings, Accounts, Manage Certificates, so its key is in this Mac's keychain.
3. Owner: register each device under Certificates, Identifiers & Profiles, Devices: the iPhone by its UDID (Finder shows it with the phone connected), and this Mac by its provisioning UDID (`system_profiler SPHardwareDataType`).
4. Owner: register the identifier (`bundle_id`) under Identifiers, an explicit App ID with Push Notifications and Associated Domains turned on.
5. Owner: make two development profiles for that identifier, one for iOS and one for macOS, each with the certificate and the device. Download them into `~/.config/yard/app/` and name them in the settings file as `[iphone] profile` and `[mac] profile`.
6. Owner: on the iPhone, turn on Developer Mode (Settings, Privacy & Security, Developer Mode; the phone restarts), then Associated Domains Development (Settings, Developer). Developer appears once the phone has been connected to Xcode.
7. Owner: on the Mac, turn on the developer mode of associated domains: `sudo swcutil developer-mode -e true`.
8. The design role: copy `signing.example.toml` to `~/.config/yard/app/signing.toml`, fill it in, and run `python3 app/install.py mac --check` and `python3 app/install.py iphone --check` until both say they are ready.
9. The design role, with the owner answering Keychain prompts: `python3 app/install.py mac`, then, with the iPhone connected by cable, unlocked, and trusting this Mac, `python3 app/install.py iphone`.
10. Owner: on the iPhone, trust the developer under Settings, General, VPN & Device Management, then open Yard. On each device, open About (the app's menu on the Mac, or the version at the foot of Settings) and check the commit and the day the profile ends.

## Keeping up with Rune

Rune has no release; the app pins one commit of its `dev` branch (`Cargo.toml`). Move the pin when the app needs something Rune has added or fixed since, or when the pin is a month old, and before an app ticket that names a newer Rune. A bump is its own pull request, holding the pin and what the bump breaks, and nothing else.

```sh
python3 app/bump-rune.py            # to the tip of dev; or name a commit
```

It moves every Rune `rev` in `Cargo.toml` to the commit, makes `[patch.crates-io]` the list in Rune's own `Cargo.toml` there, and sets `rust-toolchain.toml` to Rune's version. Then it builds for this host and, on a Mac, for the iPhone and its simulator, runs clippy, and runs the tests with `UPDATE_SCREENS=1`, so a screen that moved is rewritten in `screens/` rather than failing. On a Mac it runs the start check, `yard-app --start-check`, once a file under `src/` names that flag and the host build passed (`yard/docs/design/app.md`, ticket 9): it checks that Rune's application delegate can still take the app's two push-address methods. Run it on a Mac, so every platform is built; on another host it skips what needs a Mac, says the bump is incomplete, and exits 3.

It writes `target/rune-bump.md` for the pull request: each step's result, what changed in the app's pin, the diff of the rendered screens, and what changed in Rune between the two commits (the entries its `CHANGELOG.md` and `changelog/` gained, and its commits). Say in the pull request why each screen moved.

It exits 1 when a step failed, 3 when none failed but a step that needs a Mac was skipped, and still writes the report. Fix what the bump broke, then run it again naming the old commit, since `Cargo.toml` now holds the new one; the report still shows the pin, patch list and toolchain the first run changed, which it reads from `target/rune-bump.json`:

```sh
python3 app/bump-rune.py <new commit> --from <old commit>
```

It keeps a clone of Rune in `target/rune-src`.
