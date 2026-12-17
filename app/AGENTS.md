# Working on the app

`app/` is the native Mac and iPhone client of the console, a Cargo workspace of its own on [Rune](https://github.com/anomalyco/rune). The design is `yard/docs/design/app.md`; what each screen shows, and the read it comes from, is `yard/docs/design/console-api.md`. Where the app and console-api.md differ, the doc wins. How to run and install the app is in `README.md` here.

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

The same comparison walks the screen's accessibility tree and fails on a control with no name or no role (Rune writes roles in kebab-case, `text-input` and `check-box`; a control counts by its role or by a click action). It then draws the screen at three of the device's text sizes (the default, iPhone's largest before the accessibility sizes, and the largest the kit draws), and a Mac screen at those three again at the app's own 115%, its first step on the Mac; it scrolls each view that scrolls from its top to its foot in steps of most of its height, and at each step fails on:

- a control that runs past the window's sides or foot, or that its holder cuts at the top or foot;
- a text wider than its box where it may not wrap or truncate, or taller than its box (a lost line);
- a control's text cut short at a larger size that was whole at the default. A label cut at the default size is meant to be, so the default size sets what is allowed.

The app follows the device's text size times its own step (`src/ui/text_size.rs`) through `Kit::with_text_scale`. Kept drawings are at the device's own size, 100%. At a larger size a label that truncated at the default wraps (`Fit` in `src/ui.rs`), a header grows with its Back button (`min_h`, not `h`), a row that cannot fit puts its parts on lines of their own by fit (`flex_wrap`, never a text-scale threshold), and Markdown breaks a link too long for the column (`wrap_anywhere`). `tests/text_scale.rs` runs the binary with `--text-scale` at the same three sizes, so a broken path from the flag to the drawing fails there.

When a change moves a screen on purpose, rewrite the kept drawings and read the diff before committing it:

```sh
UPDATE_SCREENS=1 cargo test
git diff screens/
```

### Screenshots

App tickets ask for screenshots on the phone and the Mac. From a lane, "screenshots" means PNGs of the headless test runtime: `SCREENSHOTS=<dir>` writes `<dir>/<drawing name>.png` beside each drawing the tests compare, from the same render the drawing's colours are sampled from, at the drawing's size and mode (`src/shots.rs`). Keep the directory outside the worktree, which yard commits whole. Through `yard slot run` the environment is cleared, so set the variable inside the command it runs: `yard slot run -- env SCREENSHOTS="$TMPDIR/shots" cargo test`. List the changed drawings against the merge base with the PR's base, not a local `main`, which may be stale:

```sh
SCREENSHOTS="$TMPDIR/shots" cargo test
git diff --name-only "$(git merge-base origin/main HEAD)" -- screens/
```

The PNGs that count are those of the drawings the branch changed: one `screens/<name>.txt` changed is `<name>.png`. The pixels come from the Linux rasteriser on a lane, so glyph edges may differ slightly from the Mac. What needs the real device (gestures, system sheets, Rune's paste prompt) stays a check on the installed build after merge (D-782-8). How the PNGs reach the PR is `yard/docs/design/descriptions.md`, section 4b.

To look at a screen as a picture, render it with no window (debug builds only). `RUNE_PREFS_DIR` keeps the run's settings apart from the app's own:

```sh
RUNE_PREFS_DIR="$(mktemp -d)" target/debug/yard-app --snap field.png --size 390x844 --scale 2
target/debug/yard-app --tree tree.json
```

## Layout

| Path | What it holds |
|---|---|
| `Cargo.toml` | Rune pinned to one commit, with the `[patch.crates-io]` entries Rune's README lists at that commit. A bump of the pin is its own pull request |
| `rust-toolchain.toml` | The Rust version Rune names at that commit |
| `src/address.rs` | The address typed at the field, read down to its origin |
| `src/client.rs` | The `Fetch` seam every read goes through, the real HTTP client with its 10 second limit, and the list of reads |
| `src/client/<read>.rs` | One read each: its `get` and the fields the app draws (`direct.rs`, `nav.rs`, `needs_you.rs`, `search.rs`, `system.rs`, `thread.rs`, `ticket.rs`, `tickets.rs`, `topics.rs`), `ticket.rs` also holding Unpark and Move to a role, `settings.rs`, which also holds the writes Settings makes, `picture.rs`, which reads a picture's bytes and sets or clears the owner's, `topics::start`, which starts a thread with a JSON `POST` (`Method::Json`), and `files.rs`, a file's fields, its bytes and its upload (`Fetch::upload`) |
| `src/pictures.rs` | Pictures: kept by hash in `pictures/` beside the settings, decoded to draw, and fitted before upload as the console fits them (1024 pixels a side, 512 KB) |
| `src/platform.rs`, `src/platform/` | Calls to Apple APIs: the one-image picker and the files picker, from the photo library or the Files picker on iPhone and the open panel on the Mac, opening a page in the browser, and the passkey prompts, signing and making one (`passkey.rs`); tests answer Rune's scripted dialog and a fake passkey (`fixtures::Passkeys`) |
| `src/time.rs` | Times in the device's zone |
| `src/profile.rs` | The development profile in the app's own bundle, and the day it ends |
| `src/ui.rs` | The About sheet, the list of screens, the choice of which to draw, and the stack of open ones on Rune's `NavigationStack`: `push` opens a screen over the one drawn, `back` returns to the one that opened it, and the edge swipe pops one. Under 900 points wide one screen is drawn; from 900, Home's left column, the main column and the rail for a thread (`open_place`, `open_thread`) |
| `src/ui/<screen>.rs` | One screen each: the address field, Home, Needs you, a channel or a role's page (`channel.rs`), Search, Settings and the screens its rows open (`section.rs`, `setting.rs`, `passkey.rs`, `answers.rs` for "Answers recorded for you" with the confirm card, and `act.rs` for the stopping controls, which send nothing until Confirm), Your picture, System (`system.rs`), and the stub that stands for a screen not built yet |
| `src/ui/ticket.rs`, `ticket_sheet.rs`, `ticket_link.rs` | The ticket page, opened at a decision when a `D-<t>-<n>` asks, and its "No ticket t-<n>" page, the Unpark and Move to a role sheets, and the links a post's `t-<n>` becomes; `tickets.rs`, the Tickets list with its tabs, filter and menus |
| `src/ui/links.rs`, `no_post.rs` | Links in a post (app.md): each reference a post names, matched outside code and links and opened where its thing lives, and the "No post #<n>" page |
| `src/ui/cards.rs` | The cards a thread draws under a post: a question's options, a form card's fields and buttons, and a permission card, each with the writes that answer it |
| `src/ui/owner_cards.rs` | The controls on the cards `yardd` writes to the owner (Ask <role>, Let it continue and Hand to a role, each with its line, and an alert's Dismiss in the card's header) |
| `src/ui/needs.rs` | Needs you: its rows, an alert's swipe to Dismiss (a touch, or the Mac trackpad's two fingers), and Select with its bar |
| `src/ui/compose.rs` | The new-thread draft at the foot of a channel: its `@` and `#` panel, the roles and channel it names, and where the thread it starts goes |
| `src/ui/mac_box.rs` | The reply box and the new-thread box on the Mac (app.md, The box on the Mac): the text row, the formatting row Aa hides, the controls row, their keys, paste and the link popover |
| `src/ui/rich.rs` | The Mac box's text: Markdown to the rich `TextEdit` and back, Markdown typed becoming formatting, Tab, the formatting buttons, links and pasted Markdown or URLs |
| `src/client/auth.rs` | Sign-in with the passkey, the fresh assertion each signed write asks for, and enrolling a passkey from a one-time code |
| `src/ui/signin.rs` | The sign-in sheet, and the session token kept in the Keychain |
| `src/ui/enrol.rs` | The "Enrol with a code" sheet, opened from the sign-in sheet and from Settings' "Add a device" |
| `src/ui/attach.rs` | Files attached to a draft: kept in `attached/` beside the settings with the draft, uploaded on Send with progress on each chip, and where a drop goes |
| `src/ui/phone_box.rs` | The reply box and the new-thread box on iPhone: one capsule while not focused, a card the width of the screen while focused, the tab bar hidden meanwhile, and the + menu that holds Photo and File |
| `src/ui/image.rs` | Files on a post: images in a wrapping row and at full size on a screen of their own, and a row for any other kind |
| `src/ui/mark.rs` | A role's mark, drawn from the console's `marks.json`, or its picture in a circle once loaded |
| `src/ui/mac.rs` | The Mac's own: the menu bar and its keys, the commands they run (next and previous thread, next that needs you, new thread, reply), the Needs you count on the Dock icon, read while the window is closed, and the window's kept size and place |
| `src/ui/text_size.rs` | The app's own text size: its seven steps, the one kept on the device, the steps screen Settings' "Text size" opens, and the Mac's Larger Text, Smaller Text and Actual Size |
| `src/ui/split.rs` | The Mac's column widths: the left column and the thread, the boundaries that drag them, the widths kept on the device, and whether the thread fits beside the channel |
| `src/ui/thread/mention.rs` | The reply box's role list on the Mac: opened by `@` typed or the @ control, filtered by what follows, picked with Return, Tab or a click, closed by Escape |
| `src/ui/thread/bar.rs` | The thread's bar: Back, "Thread" and its place, which opens it; no title |
| `src/ui/thread/rail.rs` | The thread's rail: Waiting on you, Decisions, the tickets it made and mentioned, and the threads it continues; a panel under the bar's glyph from 900 points, and the first line of the ⋯ sheet under 900 |
| `src/ui/thread/post_link.rs` | A thread opened at a post by its `#<n>`, scrolled to it and marked for 2 seconds, and the post's menu with Copy link: a right-click on the Mac, a long press on iPhone |
| `src/ui/thread/finder.rs` | Find in thread: the find bar, its field, the count and its Previous, Next and Close |
| `src/ui/thread/tick.rs` | The tick on the owner's post: a check after the last word, or on a line of its own after a block, grey then blue, its words on hover and a long press |
| `src/main.rs` | Parses the app's own flags, exiting 2 on a bad one, and starts the app with `ui::start`, which opens the prefs the flags name |
| `src/flags.rs` | The app's own flags, `--data-dir` and `--measure-state`, read as OS strings; an empty `--data-dir` is an error; every other argument is Rune's |
| `src/ui/measure.rs` | `--measure-state`: once Home has read, the window hidden (a window hide, not Command-H), minimised, or the longest channel that scrolls, foot to its real top (every older page read) and back, said only once the state is seen, or exit 3 when no list scrolls; the window calls go through its `Window` trait so a test records them |
| `src/fixtures.rs` | Tests only: a fake console serving the console's fixtures (`yard/console/fixtures/`), and the list of reads it serves |
| `src/fixtures/<read>.rs` | Tests only: one read's fixtures and the path it answers |
| `src/ui_tests.rs` | Every screen rendered with no window and compared with its kept drawing |
| `src/shots.rs` | Tests only: each compared screen written as a PNG when `SCREENSHOTS` names a directory |
| `src/access_tests.rs` | Tests only: each screen's accessibility tree walked for unnamed controls, and the screen drawn at three text sizes (a Mac screen at the app's 115% too), scrolled from top to foot at each, for clipped controls and texts |
| `src/access_walk.rs` | Tests only: the walk of an accessibility tree for a control with no name or no role, shared with `tests/text_scale.rs` |
| `tests/flags.rs` | The binary run with a bad `--measure-state`, a flag with no value, or a flag followed by another flag (`--data-dir --measure-state scrolling`), or an empty `--data-dir`: it exits 2; a non-UTF-8 directory does not panic |
| `src/live_tests.rs` | Tests only: `yardd` built from `../yard` into `target/yard-live` and started on a store `yard/examples/app_store.rs` sets up; the client's writes read back, and Home, the Mac's left column, a channel, a thread and a question card redrawn when the store changes under it |
| `tests/text_scale.rs` | The binary run with Rune's `--text-scale` flag at the same three sizes: the flag reaches the drawing, and the tree has no unnamed control |
| `tests/window/` | `run.sh`: the Mac's two boundaries dragged in a real window with Rune's `--window-script` against `serve.py`, a console on plain HTTP that serves the fixtures, then the app opened again on the kept widths. Run by hand on the Mac after `cargo build`; not part of `cargo test` |
| `screens/` | The kept drawings, one file per screen |
| `tests/fonts/` | Tests only: the monospace face the kept drawings measure code with, and its licence (SIL OFL 1.1). Not in the app's bundle |
| `run-mac.sh`, `run-ios.sh` | Build and open the app on the Mac or in the iPhone simulator |
| `install.py`, `signing.example.toml` | Build, sign and install the app on the Mac or an iPhone, from a settings file outside the repository |
| `tests/install.rs` | The install script's preflight, run with no Mac |
| `tests/ios_selectors.rs` | Every selector `src/platform/ios.rs` sends is declared in the iPhone SDK's headers, by the receiver's class when the source shows it (skips with no Xcode) |
| `bump-rune.py`, `tests/bump_rune.rs` | The script that moves the Rune pin and writes the bump's report, and its tests, run with no network |

Calls to Apple APIs will go in `src/platform/`; everything else stays plain Rust and builds on Linux and on the Mac.
