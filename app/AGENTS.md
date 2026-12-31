# Working on the app

`app/` is the native Mac and iPhone client of the console, a Cargo workspace of its own on [Rune](https://github.com/anomalyco/rune). The design is `yard/docs/design/app.md`; what each screen shows, and the read it comes from, is `yard/docs/design/console-api.md`. Where the app and console-api.md differ, the doc wins. How to run and install the app is in `README.md` here.

## Adding a screen or a read

Screens are built at once, each against fixtures (`yard/docs/design/app.md`, Tickets). Each adds one line to each shared file it touches, so two tickets do not collide:

- A screen: `src/ui/<screen>.rs` holds `pub struct <Screen>` and `pub fn view(&<Screen>, &Kit, back: bool, &Device) -> El`, where `back` is true when a screen is under it. Add `<Screen>: <screen>,` to `screens!` in `src/ui.rs`. Open it with `ui::push`; its Back button calls `ui::back`. Its kept drawings go in `screens/`, and its tests in a `#[cfg(test)] mod tests` in its own file, using the helpers `src/ui_tests.rs` shares (`runtime`, `until`, `compare` and the rest). The keys its drawing shows join `KEYS` in `drawing`, one line each.
- A screen that is not built yet: open `Screen::Stub(Stub::new("<its name>"))` in its place. It draws the name, "Not built yet" and Back, and no Back with nothing under it. Test the route, not the other screen; whichever of the two tickets merges second replaces the stub with the real screen.
- A read: `src/client/<read>.rs` holds `pub fn get(fetch, origin, …)` and its types; add `pub mod <read>;` to `src/client.rs`.
- Its fixture: `src/fixtures/<read>.rs` holds the fixtures from `yard/console/fixtures/` and `pub fn serve(path) -> Option<&str>`; add `<read>,` to `reads!` in `src/fixtures.rs`. These fixtures are test-only; the web build uses `app/showcase/` instead.

## Check

Run every Cargo command from inside `app/`, never from the repo root with `--manifest-path app/Cargo.toml`. That form uses the root toolchain instead of `app/rust-toolchain.toml`; `no matching package named `rune` found` is the sign Cargo ran from the wrong directory, not that the host is broken. For a slot, use `yard slot run -- sh -c 'cd app && cargo test --locked <filter>'`.

```sh
cd app
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

The tests open no window, so they run on any lane host and in CI.

The app also builds for the web (`README.md`, Web), where `SystemTime::now`, `std::thread::spawn` and the temporary directory panic: read the clock with `profile::now_ms`, and keep the others off the web build.

## Check a screen

Each screen has a test in `src/ui_tests.rs` that renders it with no window, from the console's fixtures, and compares its drawing with the one kept in `screens/<name>.txt`. A drawing lists each of the app's keyed elements and each text, with its place and size in points and the colours rendered there: the one most common (the background) and the one furthest from it (the ink), so text drawn in its background's colour shows as a diff.

A drawing is normally the same file on the Mac and on Linux: the tests load no font from the machine. The failed System panel at Mac size has a `-linux` reference as well: Rune bundles unhinted Inter off macOS, and the dimmed Surveyor text samples a different ink shade. So has `thread-activity-phone`, where a line scrolled up behind the header samples the foot of the header's glyphs. Both references of each compare every line and colour exactly. Sans text is Rune's bundled Inter, code is IBM Plex Mono from `tests/fonts/` (the app itself draws code in the system's monospace), and the scale and languages are fixed (`headless` in `src/ui_tests/support.rs`). A test that fails prints the first line that differs.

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

A change to a part many screens draw (the left column, the phone's bottom bar, a header) moves the drawings of nearly every screen, not only the changed module's. Then rewrite every kept drawing, not the changed module's alone. This is the one case where a builder runs the whole `--lib` suite. Repeat until no file in `screens/` changes, then run once more without `UPDATE_SCREENS`:

```sh
yard slot run -- sh -c 'cd app && UPDATE_SCREENS=1 cargo test --locked --lib'
git diff app/screens/
yard slot run -- sh -c 'cd app && cargo test --locked --lib'
```

Read `git diff app/screens/` each time and keep only the changes the ticket explains. A drawing that changed for another reason is a bug to report, not one to commit.

### Screenshots

App tickets ask for screenshots on the phone and the Mac. From a lane, "screenshots" means PNGs of the headless test runtime: `SCREENSHOTS=<dir>` writes `<dir>/<drawing name>.png` beside each drawing the tests compare, from the same render the drawing's colours are sampled from, at the drawing's size and mode (`src/shots.rs`). Keep the directory outside the worktree, which yard commits whole. Through `yard slot run` the environment is cleared, so set the variable inside the command it runs: `yard slot run -- env SCREENSHOTS="$TMPDIR/shots" cargo test`. List the changed drawings against the merge base with the PR's base, not a local `main`, which may be stale:

```sh
SCREENSHOTS="$TMPDIR/shots" cargo test
git diff --name-only "$(git merge-base origin/main HEAD)" -- screens/
```

The PNGs that count are those of the drawings the branch changed: one `screens/<name>.txt` changed is `<name>.png`. `screens/phone-layout.txt` is a layout listing of every screen, not a drawing, and has no PNG. The pixels come from the Linux rasteriser on a lane, so glyph edges may differ slightly from the Mac. What needs the real device (gestures, system sheets, Rune's paste prompt) stays a check on the installed build after merge (D-782-8). How the PNGs reach the PR is `yard/docs/design/descriptions.md`, section 4b.

To look at a screen as a picture, render it with no window (debug builds only). `RUNE_PREFS_DIR` keeps the run's settings apart from the app's own:

```sh
RUNE_PREFS_DIR="$(mktemp -d)" target/debug/yard-app --snap field.png --size 390x844 --scale 2
target/debug/yard-app --tree tree.json
```

## QA driver

An exploratory QA job walks the app as a user would, through a driver (t-1027): the ignored test `qa::drive_from_stdin` in `src/qa.rs`. It starts a throwaway `yardd` seeded from `yard/examples/app_store.rs`, as `src/live_tests.rs` does, never the production store, then the app headless against it at the iPhone's size on Home. It reads one command a line on stdin and answers each with one JSON line; libtest prints lines of its own, so the replies are the lines that start with `{`. The first is `{"ok":true,"ready":true}`. The flows it walks and the job's brief are `qa/`.

```sh
yard slot run -- env QA_SHOTS="$TMPDIR/qa" cargo test --lib qa::drive_from_stdin -- --ignored --exact --nocapture < commands.txt
```

To drive it a line at a time, feed it from `tail -f` on a file and append to the file.

Every reply is `{"ok":true,...}` with the fields below, or `{"ok":false,"error":"..."}`. A refused command changes nothing it has not already done, and the next line is read as usual.

| Command | Does | Answers |
|---|---|---|
| `size iphone\|narrow\|ipad\|mac` | Restarts the app on the same store at that size, on Home: iPhone 390 by 844, the narrowest iPhone 320 by 568 (both laid out as on iPhone), iPad 834 by 1194 (laid out as on iPhone, as a real iPad is), and the Mac 1100 by 720 (laid out as a window), in points | `w`, `h` |
| `elements` | Lists what is on screen | `elements`: `[{key,label,rect:[x,y,w,h]}]` |
| `tap <key>` | Taps the element's centre | `at`: `[x,y]` |
| `tap <x> <y>` | Taps a point | `at` |
| `swipe <key> <dx>` | Drags from the element's centre by `dx` points, right when positive, by touch at every size; it is horizontal only | `at` |
| `scroll <key> <dy>` | Scrolls the scrollable element `key`, or the innermost scrollable under it, by `dy` points, positive down, through the wheel input (D-1027-2) | `at`: where the wheel was sent |
| `scroll-to <key>` | Scrolls the nearest scrollable holding `key` until it is fully visible; refused with "not found" when no element has the key or no scrollable holds it | `at`: the element's centre |
| `type <key> <text>` | Types the text into the text field keyed `key`, or the only one inside it, else into the field that tapping `key` focuses; a field that has focus is not tapped again. `\n` in the text is Return. Refused when no text field has focus | `at` |
| `back` | The platform's back. An open sheet or dialog closes first, on every size, and the screens stay. Else on iPhone and iPad the back gesture, a swipe from the left edge; on the Mac Escape. With nothing to go back to it is refused, "nothing to go back to" | |
| `frames <n>` | Runs `n` frames of 1/60 s, at most 1,200 a command; it does not wait on the clock, so a read off the UI thread lands on a later frame and the caller reads `elements` again | |
| `shot <name>` | Writes `<name>.png` (letters, digits, `-` and `_`) under `QA_SHOTS`, else a `yard-qa-shots` directory in the system's temporary directory, through `shots::write` | `path` |
| `store <step>` | Changes the store while the app runs (below) | as below |

elements lists only visible elements with a non-zero rect (D-943-2): an element leaving, transparent, or outside the window is not listed, nor one that a scrolling list or pane clips away, nor one with no key and no name, label or text. `label` is its accessible name, else its label, else its text. Tap, swipe and type run 10 frames after the input, so what they open has settled; `key` is the first visible element with that key, and a tap on it lands at the centre of the part that shows.

| Store step | Adds | Answers |
|---|---|---|
| `work <name>` | A channel | `slug` |
| `thread <slug> <text>` | A thread in that channel | `id` |
| `ask <title>` | A question to the owner, in Needs you | `id` |
| `card <title>` | A question with a form card | `id` |
| `note <thread id> <text>` | A reply in that thread | `id` |
| `dm <text>` | A Direct message from flywheel to the owner, on flywheel's page | `id` |

Home reads every 10 s of frame time, so `frames 620` after a store step lets it show. A run takes at most 300 commands (`qa::BUDGET`); after that every command is refused. The render is the tests' headless one, Linux's rasteriser with the fonts of Check a screen, so a finding says it was seen headless; what needs the real device stays with the owner's install.

## Where code goes

Each file opens with a header saying what it holds; read it before editing the file. Calls to Apple APIs will go in `src/platform/`; everything else stays plain Rust and builds on Linux and on the Mac. The one exception is `src/bin/notify.rs`, the notification service extension of the Mac and the iPhone: a binary of its own so it links none of Rune, which includes `push_key.rs` and `platform/keychain.rs` by path.
