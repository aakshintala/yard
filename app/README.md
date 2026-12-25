# The Yard app

A native client of the console for the Mac and the iPhone, in one Rust codebase on [Rune](https://github.com/anomalyco/rune), a native UI framework for Rust. The design is `yard/docs/design/app.md`; what each screen shows is `yard/docs/design/console-api.md`.

`app/` is a Cargo workspace of its own, so building `yardd` never builds Rune. It speaks JSON to `yardd` and shares no crate with it.

How the code is laid out, how to add a screen or a read, and how the tests check each screen are in `AGENTS.md` here.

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

## Web

The app also builds for a browser. It opens on sample data (the console's fixtures) and does not talk to a Yard yet: every write answers "not available yet".

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version <the wasm-bindgen version in Cargo.lock> --locked
./build-web.sh /tmp/yard-web      # the release bundle; prints its size
python3 -m http.server 8000 -d /tmp/yard-web   # then open http://localhost:8000
node web-test.mjs /tmp/yard-web   # headless Chromium (CHROME=<path> if none is on PATH), Node 22 or newer
```

The build needs `clang` (on a Mac, one that targets wasm32, such as Homebrew's `llvm`).

## Linux

Rune loads `libxkbcommon` and `libwayland-client` at run time and needs no headers to build. To open a window or run Rune's keyboard tests on Debian or Ubuntu:

```sh
apt-get install libxkbcommon0 libxkbcommon-x11-0 libwayland-client0 mesa-vulkan-drivers
```

## Install

### Linux packages

From the repository root, on x86-64 or ARM64 Linux:

```sh
bash app/package-linux.sh
```

This builds the release app and Rune's packager at the commit in `Cargo.toml`,
then writes a `.deb` and a `.tar.gz` under `app/target/package-linux/`.
It needs the pinned Rust toolchain, Cargo, Zig, `cargo-zigbuild`, a C compiler (`cc`), `pkg-config`, Git,
Python 3, `dpkg-deb` and GNU tar. It names missing commands before building,
needs no sudo and installs nothing. The release build uses `cargo-zigbuild` and
Zig to target glibc 2.39, so a newer build host does not raise the Ubuntu 24.04
runtime floor. Install these build tools yourself before running the script
(for example `cargo install cargo-zigbuild --locked` and a Zig release supported
by it); the script never installs them. The checked combination is Zig 0.15.2
and `cargo-zigbuild` 0.20.1. Cargo needs access to the pinned sources
and dependencies (or a populated cache). The version comes from `Cargo.toml`.

On Ubuntu 24.04+ or Debian 13+, install the file for your processor:

```sh
sudo apt install ./yard-app_0.1.0_amd64.deb   # ARM64: *_arm64.deb
```

Yard appears in the app menu with its icon. The package installs the Linux
libraries above and recommends `fonts-noto-cjk` and `fonts-noto-color-emoji`;
keep those recommendations to avoid boxes for CJK and emoji. To update, quit
Yard and install the newer file the same way. Remove with
`sudo apt remove yard-app`; settings are retained. No service, login item or package source is
installed.

On other distributions, install equivalent libraries and fonts, unpack the
`.tar.gz`, and run `<unpacked>/usr/bin/yard-app`. Replace that directory after
quitting to update; delete it to remove. The archive has the same files as the
package, under `usr/`, but does not guarantee compatibility with an older libc.

The package check uses a small stand-in binary, not a release build (and needs
neither Zig nor `cargo-zigbuild`):

```sh
python3 -m unittest discover -s app/tests -p 'package_linux.py'
```

It invokes the real pinned Rune packager and checks both archives, dependency
fields, desktop entry, icon dimensions and matching pins. `--binary FILE` on
the package script is the test path for supplying an already-built binary.
Rune currently omits dependency fields and extra icon sizes; the script adds
those to Rune's output and repacks it (design: app.md, Install).

### Mac and iPhone

`install.py` builds the app, signs it for development with the owner's certificate and profile, and installs it: on the Mac into `/Applications`, on an iPhone over the cable or the network.

```sh
python3 app/install.py mac       # or: iphone
python3 app/install.py iphone --check   # the preflight alone
```

It reads `~/.config/yard/app/signing.toml`, or the file `--settings` or `YARD_APP_SIGNING` names. `signing.example.toml` lists its keys; the script refuses a file that still holds any of its values. Its first act is a preflight: the settings file, that the profile is for the file's team and identifier and allows push and associated domains, the pinned Rust toolchain and, for the iPhone, the `aarch64-apple-ios` and `aarch64-apple-ios-sim` targets, and a certificate in the keychain that the profile allows. It lists everything missing at once, with how to add it.

Signing may stop on a Keychain prompt for the certificate's key, which the owner answers. The build writes the commit it was made from into the bundle's `Info.plist`; the About sheet shows it and the version, read from there, with the day the profile ends, which the app reads from the profile in its own bundle. From 14 days before that day Home shows a line saying so. A build with no profile (`run-mac.sh`, the simulator) shows neither.

If Yard is running, the Mac install first asks it to quit, as the Quit menu item would, and opens the new copy once it is installed: a running app whose bundle is replaced under it can no longer show the open panel. If it has not quit after 10 seconds, the install stops with status 1 and leaves the installed app as it was; quit it, then run the script again. The script never kills it.

The open panel is Rune's (`Tx::open_file`, `Tx::open_files`), shown as a sheet on the window and never run modally, so when AppKit's panel service fails (it did on a replaced bundle) the event loop keeps running and the app stays responsive (t-827). It needs AppKit's panel service, so it has no unit test; to check it by hand, open the installed Yard, then replace its bundle under it without the script's quit (`ditto target/install/mac/Yard.app /Applications/Yard.app` after an install built elsewhere, or `codesign --force --sign - /Applications/Yard.app`), wait a minute and press attach in a draft. If the panel opens, the bundle still matched: change the bundle again and retry. When AppKit logs `Unable to display open panel` (Console, `com.apple.AppKit`) and shows its alert, the app must still answer clicks, scroll, and quit with Cmd-Q.

### A keychain for remote installs

The login keychain refuses to sign for a remote session. To install over one, keep the certificate and its key in a keychain of their own and name it at the top of the settings file as `keychain`. The script then looks for the identity only there, so the copy in the login keychain does not count as a second certificate, and passes it to every `codesign --sign` call. While it signs, it puts that keychain first in the user's search list, and then puts back the list as it was, also when signing fails or the session drops. There is nothing to add to the list by hand.

Once, on the Mac: export the certificate with its key from Keychain Access as a `.p12` file, then

```sh
KC="$HOME/Library/Keychains/signing.keychain-db"
security create-keychain "$KC"              # asks for a new password for it
security set-keychain-settings "$KC"        # no lock after a time
security import certificate.p12 -k "$KC" -T /usr/bin/codesign
security set-key-partition-list -S apple-tool:,apple: -s "$KC"   # lets codesign use the key without a prompt
```

Delete the `.p12` file afterwards.

The keychain is locked again after a restart. In the remote session, before the install:

```sh
security unlock-keychain "$HOME/Library/Keychains/signing.keychain-db"   # asks for its password
security list-keychains -d user > "$HOME/.config/yard/app/keychains.before"   # the search list, to put back by hand
```

A script killed with `SIGKILL` cannot put the search list back, and may leave the signing keychain first in it. Put back the saved list, in its order:

```sh
xargs security list-keychains -d user -s < "$HOME/.config/yard/app/keychains.before"
```

Do this before you save the list or run the script again: both would take the changed list for the original. If the script cannot put the list back itself, it exits with an error and prints a command that does, with the list as it was.

A profile lasts a year. To renew it, make it again on the developer site, replace the file the settings name, and run the script again.

### First install

Each step names who does it. The owner's steps need the Apple account or a hand on the device.

1. Owner: a paid Apple developer membership. A free team has neither push nor associated domains. Its Team ID (developer.apple.com, Membership) is `team`.
2. Owner: an Apple Development certificate for this Mac, made in Xcode under Settings, Accounts, Manage Certificates, so its key is in this Mac's keychain.
3. Owner: register each device under Certificates, Identifiers & Profiles, Devices: the iPhone by its UDID (Finder shows it with the phone connected), and this Mac by its provisioning UDID (`system_profiler SPHardwareDataType`).
4. Owner: register the identifier (`bundle_id`) under Identifiers, an explicit App ID with Push Notifications and Associated Domains turned on.
5. Owner: make two development profiles for that identifier, one for iOS and one for macOS, each with the certificate and the device. Download them into `~/.config/yard/app/` and name them in the settings file as `[iphone] profile` and `[mac] profile`.
   For the iPhone's notification extension, which shows a thread's title: register a second explicit App ID, `<bundle_id>.notify`, with no capabilities, make an iOS development profile for it with the same certificate and the iPhone's device (the install refuses a phone either profile leaves out, one named as `[iphone] device` too), and name it as `[iphone] notify_profile`. For the Mac's, use the same App ID: make a macOS development profile for it with the same certificate and this Mac's device, and name it as `[mac] notify_profile`. Without its profile, either app installs with no extension and its notifications show the role only.
6. Owner: on the iPhone, turn on Developer Mode (Settings, Privacy & Security, Developer Mode; the phone restarts), then Associated Domains Development (Settings, Developer). Developer appears once the phone has been connected to Xcode.
7. Owner: on the Mac, turn on the developer mode of associated domains: `sudo swcutil developer-mode -e true`.
8. The design role: copy `signing.example.toml` to `~/.config/yard/app/signing.toml`, fill it in, and run `python3 app/install.py mac --check` and `python3 app/install.py iphone --check` until both say they are ready.
9. The design role, with the owner answering Keychain prompts: `python3 app/install.py mac`, then, with the iPhone connected by cable, unlocked, and trusting this Mac, `python3 app/install.py iphone`.
10. Owner: on the iPhone, trust the developer under Settings, General, VPN & Device Management, then open Yard. On each device, open About (the app's menu on the Mac, or the version at the foot of Settings) and check the commit and the day the profile ends.
11. Owner: after an install with `notify_profile`, open Yard on the iPhone once so it sends its key, lock the phone, and wait for a thread that needs you: its notification shows the thread's title under the role's name, not "needs you". On the Mac, open Yard once after `install.py mac` with `[mac] notify_profile`, and the next notification shows the title the same way.

## Keeping up with Rune

Rune has no release; the app pins one commit of its `dev` branch (`Cargo.toml`). The pin moves once a day by its own ticket. It also moves at once when Rune ships something the app has asked for, and before an app ticket that names a newer Rune. A bump is its own pull request, holding the pin and what the bump breaks, and nothing else.

```sh
python3 app/bump-rune.py            # to the tip of dev; or name a commit
```

It moves every Rune `rev` in `Cargo.toml` and `package-linux-rune-rev` (the Linux packager's commit) to the commit, makes `[patch.crates-io]` the list in Rune's own `Cargo.toml` there (and removes the table when Rune lists none), and sets `rust-toolchain.toml` to Rune's version. Then it builds for this host and, on a Mac, for the iPhone and its simulator, runs clippy, and runs the tests with `UPDATE_SCREENS=1`, so a screen that moved is rewritten in `screens/` rather than failing. On a Mac it runs the start check, `yard-app --start-check`, once a file under `src/` names that flag and the host build passed (`yard/docs/design/app.md`, ticket 9): it checks that Rune's application delegate can still take the app's two push-address methods. Run it on a Mac, so every platform is built; on another host it skips what needs a Mac, says the bump is incomplete, and exits 3.

It writes `target/rune-bump.md` for the pull request's body: each step's result, what changed in the app's pin, the diff of the rendered screens, and what changed in Rune between the two commits (the compare link, the count of commits, the lines its `CHANGELOG.md` gained, and each file `changelog/` gained by its first heading, newest first). The report is at most 60,000 characters, under GitHub's cap on a body; titles that do not fit are counted in its last line, `and K more`, with the compare link. `target/rune-bump-full.md` holds the whole: each changelog file's text and every commit. Say in the pull request why each screen moved.

It exits 1 when a step failed, 3 when none failed but a step that needs a Mac was skipped, and still writes the report. Fix what the bump broke, then run it again naming the old commit, since `Cargo.toml` now holds the new one; the report still shows the pin, patch list and toolchain the first run changed, which it reads from `target/rune-bump.json`:

```sh
python3 app/bump-rune.py <new commit> --from <old commit>
```

It keeps a full clone of Rune in `target/rune-src`, and clones again in full over a partial clone (`--filter=blob:none`) an earlier version left, since reading a blob such a clone lacks has to fetch it and can fail.
