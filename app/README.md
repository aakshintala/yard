# The Yard app

A native client of the console for the Mac and the iPhone, in one Rust codebase on the Rune toolkit. The design is `yard/docs/design/app.md`; what each screen shows is `yard/docs/design/console-api.md`.

`app/` is a Cargo workspace of its own, so building `yardd` never builds Rune. It speaks JSON to `yardd` and shares no crate with it.

## Layout

| Path | What it holds |
|---|---|
| `Cargo.toml` | Rune pinned to one commit, with the `[patch.crates-io]` entries Rune's README lists at that commit. A bump of the pin is its own pull request |
| `rust-toolchain.toml` | The Rust version Rune names at that commit |
| `src/address.rs` | The address typed at the field, read down to its origin |
| `src/client.rs` | The reads (`GET /api/nav`, `GET /api/topics/{id}`) behind the `Fetch` seam, and the real HTTP client with its 10 second limit |
| `src/time.rs` | Times in the device's zone |
| `src/ui.rs` | The screens: the address field, then Home |
| `src/main.rs` | Starts the app |
| `src/fixtures.rs` | Tests only: the console's fixtures (`yard/console/fixtures/`) and a fake console serving them |
| `src/ui_tests.rs` | Every screen rendered with no window and compared with its kept drawing |
| `screens/` | The kept drawings, one file per screen |
| `run-mac.sh`, `run-ios.sh` | Build and open the app on the Mac or in the iPhone simulator |

Calls to Apple APIs will go in `src/platform/`; everything else stays plain Rust and builds on Linux and on the Mac.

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
