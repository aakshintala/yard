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

## Where code goes

Each file opens with a header saying what it holds; read it before editing the file. Calls to Apple APIs will go in `src/platform/`; everything else stays plain Rust and builds on Linux and on the Mac.
