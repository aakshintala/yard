# The Mac app's memory, CPU and energy

The memory and idle-CPU budget is in [app.md](app.md), Budget.
Items marked UNVERIFIED are claims nobody has checked; OPEN marks a measurement not yet taken.

## How to measure

Every step runs from a terminal on the Mac with no extra permission, against the installed app (`/Applications/Yard.app`) signed in to the running console.
Write the output under `$TMPDIR`, never in the repo.

1. Quit the app, then start it: `open -a /Applications/Yard.app`.
   Wait 60 seconds for the first reads to land.
2. Note the window's size: `window.size` in `~/Library/Application Support/dev.yard.app/prefs.json`, in pixels.
   The largest part of the footprint scales with it.
3. Take a snapshot.
   `P` is the pid of the copy you measure: with the installed app running alone, `P=$(pgrep -x yard-app)`; with a second copy beside it (step 4), the pid captured when you launched that copy, since `pgrep` would return both:
   - `footprint -p $P`: the physical footprint by category.
     This is the number Activity Monitor's Memory column shows.
   - `vmmap --summary $P`: the same by region, with resident and swapped sizes.
   - `heap -s $P`: the live malloc heap, its node count and fragmentation.
   - `ps -o rss,%cpu,time -p $P`: resident size.
   - `top -l 31 -s 2 -pid $P -stats pid,cpu,power,idlew,mem,threads`: CPU and energy impact, every 2 seconds for a minute.
     Drop the first sample (it has no interval) and average the rest.
4. Repeat step 3 in each state, with a copy that puts itself there (`app.md`, The toolkit), so no key press and no Accessibility permission is needed.
   Seed a scratch directory with the console's address and start one copy per state, beside the owner's copy:
   ```sh
   D=$(mktemp -d); cp ~/Library/Application\ Support/dev.yard.app/prefs.json "$D/"
   /Applications/Yard.app/Contents/MacOS/yard-app --data-dir "$D" --measure-state hidden 2> "$TMPDIR/state.log" &
   P=$!; trap 'kill $P 2>/dev/null' EXIT
   ```
   Wait for `yard-app: measuring hidden` in `$TMPDIR/state.log`, then run step 3 with the `$P` you captured at launch (skip its `pgrep`), and `kill $P` when done.
   The `trap` stops the copy if the shell or script ends first, so no measuring copy is left running.
   Do the same with `minimised` and `scrolling`.
   `hidden` is a whole-app hide, the state a user's Command-H leaves (`app.md`, The toolkit); before t-1108 it was a window hide, and the hidden rows below were taken that way.
   `scrolling` exits 3 with `measuring scrolling: unavailable, no list scrolls` when no channel's list scrolls: measure against a console with a long channel.
   Energy is `top`'s power column, which needs no sudo.
   The hour of normal use still needs a person.

For where malloc memory goes by caller, quit the app and start it with stack logging on: `MallocStackLogging=full /Applications/Yard.app/Contents/MacOS/yard-app &`.
Then, with `P=$(pgrep -x yard-app)`:

- `malloc_history $P -callTree -invert -consolidateAllBySymbol > $TMPDIR/callers.txt`: live bytes by calling function, largest first.
  (`-invert` puts the allocating function at the top; `-highWaterMark` shows the peak instead of now.)
- `heap $P --addresses=all > $TMPDIR/addrs.txt` lists live objects by address and size; `malloc_history $P <address>` then gives the stack that allocated one.

Both commands were run against a test process started with `MallocStackLogging=full`, where `malloc_history -callTree` showed the allocating callers with their byte totals.
Both have been run against the installed app (t-753): its signing lets them attach with no extra permission.
The installed build does not log from launch, though.
Measured (t-753, build 949): `malloc_history` says "Stack logging was dynamically enabled in target process after it was launched so no backtraces are available for earlier allocations", with logging on for 72.0 s of the app's 77.3 s life, and counts the blocks with no stack: 1,015 blocks, 40 KB, of a 7.8 MB heap.
So a caller breakdown covers everything but the first 5 seconds' live allocations, and "nothing at launch" is a claim about those 5 seconds that needs `malloc_history`'s own "no stack" line beside it.
UNVERIFIED: why the variable is not honoured (the signed app's hardened runtime is the likely cause).
To leave the owner's settings alone, start the copy with `--data-dir` seeded as in step 4 plus a copy of `pictures/` (without it no avatar is decoded), take `P=$!`
and read the heap 60 seconds or more after launch.
`MallocStackLogging=1` is the lite mode: it records no stacks for what was allocated before it started and cannot show the high-water mark, so use `full`.

For GPU memory by resource (glyph atlas, images, avatars), record in Instruments' Metal System Trace, with the output kept out of the checkout.
Attaching works with no sudo and no Accessibility: `xctrace record --template 'Metal System Trace' --attach $P --time-limit 5s --output "$TMPDIR/metal.trace"`, then `xctrace export --input "$TMPDIR/metal.trace" --xpath '/trace-toc/run[1]/data/table[@schema="metal-resource-allocations"]'`.
Measured: an attach to a running app leaves that table and `metal-current-allocated-size` empty (the trace records only allocations made while it runs), and `metal-object-label` holds command buffers and system heaps, not the app's textures.
The per-resource list needs `--launch` on a fresh start: `xctrace record --template 'Metal System Trace' --time-limit 75s --output "$TMPDIR/metal.trace" --launch -- /Applications/Yard.app/Contents/MacOS/yard-app --data-dir "$D"`, with `$D` seeded the same way.
Measured (t-753): this fills `metal-resource-allocations` with every texture and buffer and its allocating stack, with no sudo.
The first run waited about 5 minutes before it started the app; the second started it at once.

## At rest, window open

The window's triple-buffered swap chain scales with its pixel area.
Hidden and minimised states retain drawable surfaces (see below).

The 259 MB peak at start is transient.
Part of it is measured: Rune's damage target, a fourth full-window texture of 32.56 MiB, lives for the first 12 seconds ("The heap and the GPU memory by part").
The rest is driver-side GPU memory the process owns for a second or two after launch (Peak over the hour, below).

## The heap and the GPU memory by part

Two readings.
"At launch" is build 949, started fresh on 2026-12-16 with the owner's copy closed, window 3600 × 2260 pixels, Home open, signed in (t-753).
The GPU column is a Metal System Trace from launch (`metal-resource-allocations`, 75 s); the heap column is a second start under `MallocStackLogging=full`, read 75 s after launch with `heap -s` and `malloc_history -callTree -invert -consolidateAllBySymbol`.
"After 3 h" is build 711 after 2 h 53 min of normal use, read with `footprint`, `vmmap` and `heap` (footprint 143 MB, a window of the same size).

| Part | At launch | After 3 h | How known |
|---|---|---|---|
| Avatars | 84 KB in the heap, nothing on the GPU | at most 0.2 MB | Measured at launch: `yard_app::pictures::rgba` holds 84 KB live, one picture decoded to at most 144 × 144 (`pictures.rs`, `DRAWN_SIDE`). The trace shows no image texture, so Home draws no avatar through the image atlas. After 3 h is the bound from the one picture on disk (91 KB); each role added is about 0.17 MB |
| Store of posts | 0 at launch | not split out | Measured at launch: no allocation sits under a posts reader. Home holds no posts until a channel opens. UNVERIFIED after 3 h: that the 4.8 MB of small nodes are posts; a launch, a channel opened and a second `malloc_history` would show it |
| Client reads, decoded (roles, systems, navigation) | 20 KB | not split out | Measured at launch: every stack through `yard_app::client` reads and their `serde_json` decoding holds 20 KB in 204 nodes (`roles`, `system`, `nav`). These are not posts; they are listed apart so the row above stays the store of posts |
| Rust heap, all live nodes | 7.8 MB in 38,015 nodes | 14.9 MB in 62,916 nodes | Measured both times with `heap -s`. At launch, from the exact sizes on its `Sizes:` line: 37,139 nodes under 1 KB (3.1 MB), 629 of 1 to under 4 KB (1.2 MB), 240 of 4 to under 128 KB (2.6 MB), 7 of 128 KB or more (0.9 MB; the largest 144 KB); the four add to 38,015 nodes and 7,823,000 bytes, the `heap -s` total. After 3 h: 61,700 under 1 KB (4.8 MB), 841 of 1 to 4 KB (1.4 MB), 362 of 4 to 128 KB (4.2 MB), 13 of 128 KB or more (4.1 MB; the largest 1.5 MB) |
|  of which nodes of 128 KB or more | 0.9 MB in 7 nodes | 4.1 MB in 13 nodes, callers not known | Measured at launch, from `heap --addresses=all` (the allocating function of each node) and the `malloc_history` stacks: four of 128 KB are `ureq`'s transport output buffers (`LazyBuffers`, 512 KB, two per connection, under `rustls` `ChunkVecBuffer::write_to`); two of 128 KB are Rune's paint build growing a `Vec` (`RuntimeCore::build`, 256 KB); one of 144 KB is the `aws-lc` jitter entropy collector (`jent_zalloc`, run once by `tree_jitter_initialize`). UNVERIFIED after 3 h: which callers own the six more and the 1.5 MB node; they grow with use, so a launch reading cannot name them |
|  of which nodes of 4 to 128 KB | 2.6 MB in 240 nodes | 4.2 MB in 362 nodes | Measured at launch, from `heap --addresses=all` (taken seconds after the `heap -s` above, so 241 nodes, 2.7 MB), allocating function and its bytes, largest first: Swift runtime metadata 240 KB (15 nodes), Objective-C method caches 220 KB (45), dyld thread-local variables 140 KB (5), Rune's upload buffer (`rune_render` `Renderer::prepare_inner_impl`) 112 KB (1), Rune's paint build `Vec` growth 108 KB (8), the Metal render context 103 KB (2), ICU sets 89 KB (4), CoreFoundation dictionaries 83 KB (7) and data 73 KB (6), the glyph atlas's CPU page 64 KB (1), Rune's runtime state 48 KB (1) and window host 48 KB (1). Those are 1.2 MB of the 2.7; the rest is allocations of 48 KB or less each. UNVERIFIED after 3 h, as above |
| Glyph atlas, CPU copy | 104 KB | not split out | Measured at launch: one `rune_text` atlas `SparsePage` of 64 KB plus 40 KB of glyph-cache entries (142 nodes). The source-derived 256 KiB start does not hold for this build: the page grows on demand |
| Heap fragmentation | 7 MB | 19.5 MB | Measured: at launch `MALLOC_SMALL` is 15 MB dirty for 7.8 MB live. After 3 h the zone holds 77.6 MB of address space and 33 MB of it dirty for 14.9 MB live: the heap grew from 17 MB to 33 MB, live data from 9 MB to 14.9 MB, and the other 11 MB is free space the allocator has not returned |
| GPU memory, all parts | 8.1 MB | 12.1 MB | Measured with `footprint`: `IOAccelerator` dirty 3.4 MB plus graphics memory owned by the app but not mapped into it (4.7 MB at launch, 8.7 MB after 3 h). The swap chain is not in this row: it is IOSurface |
|  of which glyph atlas, GPU | 2.06 MiB | not split out | Measured at launch: one 2048 × 1024 `R8Unorm` texture, made by Rune's renderer on its prewarm thread; it did not grow to 2048 × 2048 in 75 s. UNVERIFIED after 3 h: that it is still one page |
|  of which image atlas (avatars included) | 0 | not split out | Measured at launch: no `RGBA` texture is made in 75 s on Home. After 3 h, from Rune's source, a page is 1024 × 1024 four-byte pixels (4 MiB), up to 10 pages; the 4 MB the GPU row grew by fits one page. UNVERIFIED: how many pages are made after channels with pictures are opened |
|  of which buffers | 2.4 MiB | not split out | Measured at launch: the Metal driver's own heaps, made when Rune requests the device, are 16 buffers of 128 KiB (2.0 MiB) plus a 128 KiB render context; Rune's draw buffers (renderer, compact glyphs, staging) are 0.3 MiB |
|  of which not in the trace | 3.6 MB | not split out | Measured: `footprint`'s 8.1 MB less the 4.5 MiB of resources the trace lists. UNVERIFIED: what it is; the trace lists textures and buffers, not the driver's command buffers or compiled pipelines |

How far the caller figures reach: the bucket sizes and the nodes of 4 KB or more come from `heap` and are exact.
The caller by stack comes from `malloc_history`, which has no stack for 40 KB of live blocks (above) and whose call graph holds 37,082 of the 38,015 nodes.
The by-owner share of the nodes under 4 KB (`yard_app::client` 20 KB, the glyph cache 40 KB) is read from the leaves of that graph that parse cleanly; a parser that loses leaves understates a share, so read those as lower bounds.
The readings are kept in `app-footprint-heap-b949.txt` (the `heap -s` totals, every node of 4 KB or more with its allocating function, the `malloc_history` stack gap, the stacks of the nodes of 128 KB or more, and the nodes under `yard_app::client` and the glyph cache), and `bash yard/scripts/footprint-heap-check.sh` checks them: the four buckets of the `Sizes:` line must equal its node and byte totals, the seven nodes of 128 KB or more must have the owners named above, the stack gap must read 1,015 blocks and 40 KB, and each figure must appear in this table.
What the script cannot check, and the file shows only for reading, is the caller shares under 4 KB and the Rune paint build subtree total (332 KB, 13 nodes) taken from the call graph.
The 4 to 128 KB list above comes from the kept `heap --addresses=all` section, which ran 7 s after `heap -s` and sees 241 nodes, not 240.

The trace also shows the swap chain from launch: three `CAMetalLayer` drawables of 31.70 MiB each (3600 × 2260 × 4 bytes), 95.1 MiB of IOSurface.
And one more full-window texture: Rune's damage target (`rune_render` `arm_damage_target`), 32.56 MiB, made 1.2 s after launch and freed 11.7 s later.
That texture is part of the peak at start.

What this changes: the heap at launch is 7.8 MB live, and posts are almost none of it; most of it is the system frameworks, the window and Rune.
The growth to 143 MB after three hours is mostly free heap (fragmentation), and live data grew by about 7 MB.
A budget on the footprint at an hour needs to allow for it; the next measurement is whether the zone keeps growing over a day.

## Ordinary-app timing and repeatable footprint run

The chief runs `bash app/measure-app-mac.sh "$TMPDIR/app-measure-report.txt" "$TMPDIR/yard-measure-prefs.json"` on an unlocked, logged-in Mac after merge, with the second argument a previously prepared scratch `prefs.json` containing the console address.
Omit it for an empty, unsigned copy; in that case Home and data-dependent figures can be unmeasured.
Do not pass the owner's live settings file: the runner copies only the supplied seed into a fresh directory for each process, and gives that process its own temporary directory as well.
It builds the ordinary release binary, never installs it, and terminates only child processes it started.
Record in this document whether other builds were running.
The report itself belongs outside the repo.

Before the thread scroll is positioned, the run exposes all already-read posts so reaching the top cannot reveal another window during capture.

`--measure-app` requires `--data-dir` and emits one `yard-app-measure` JSON line per available figure, with `signal` `frame_drawn`.
Process creation comes from the Mac kernel's process start timestamp; Home content is counted on the first submission callback after its nav read succeeds.
Opening starts at the app's navigation action, not at a synthetic mouse click; first frame and first frame containing the available data are separate.
The measurement opens each screen twice.
A channel is selected from Home; a thread with at least ten replies is selected from that channel's loaded rows.
A Direct page requires a role with messages.
A screen that never supplies data has no figures, including its first frame.
To choose the channel for scrolling, the run counts all loaded pages of every visible channel; an incomplete scan is unmeasured.
The long thread for scrolling has at least ten replies and is the one with most replies among those channel rows.
Each scroll moves from the foot to the top; the report lists the median, nearest-rank 95th percentile, slowest interval and number over 16.7 ms.
Intervals are between Rune's drawn callbacks during the scroll: **submission-side**, including scheduling, not verified physical scanout (`pages.md`).
When a scroll cannot be measured, the run prints `yard-app-scroll-unmeasured channel: <reason>` or `yard-app-scroll-unmeasured thread: <reason>` instead of that scroll's four figures.
The report includes these per-run lines with the timing lines; a missing or invalid figure remains unmeasured in the summary.
If the driver did not report a scroll and its four figures are missing or invalid, the report prints a reason saying the output is missing or invalid and the run may not have finished.

The runner makes five copies per state: open, hidden, minimised and sustained scrolling.
It waits for a drawn callback and, for the last three, the existing state confirmation; no confirmation, including when the screen is locked, means unmeasured rather than a zero.
After the state settles it takes the step 3 `footprint`, `vmmap`, `heap`, `ps` and 31 `top` samples.
It drops the first `top` sample and reports the mean of 30 for CPU and energy impact.
The summary reports the median and maximum of the five runs only when all five valid readings exist.
Missing, malformed, duplicate or non-finite timing lines are unmeasured, not launch-time substitutes.
This run does not send the figures anywhere.

### First sample-data run

On 2026-12-31 the Mac run used app `e17bb9e6` and sample data (P-23711).
The first picture was 0.11 s and Home 0.18 s; first launch was 1.4 s and 1.6 s respectively.
Screen openings were under 35 ms; memory was 60 MB open, 42 MB hidden and 173 MB scrolling.
Channel and thread scroll smoothness were unmeasured, without a recorded reason; a new Mac run is needed to identify it.
The scrolling state showed 0.6% CPU, so this result does not establish sustained movement on the Mac.
The headless scrolling-state test checks the list's actual offset repeatedly reaches both ends; it does not verify the Mac run.

## The heap by caller, an hour after start

UNVERIFIED: how much the app was used in the measured hour; a day-long reading is still the test of whether the zone keeps growing.

## Peak over the hour

Measured 2026-12-17 (t-1015) with the installed build, window 2200 × 1440 pixels, on a scratch copy (`--data-dir` empty, not signed in, no posts).
The owner saw the footprint go from 85 MB to 225 MB and back to 152 MB within two minutes, an hour and a half into use (build 1039, window 3600 × 2260), with `Physical footprint (peak)` at 349 MB.

The burst is driver-side GPU memory the process owns, not an app buffer and not a Metal resource the app or Rune makes.
It appears on a bare launch, with no sign-in, no posts and no channel open, so the launch burst is not caused by posts, threads, reads or channel switches.
That says nothing about the separate burst in the owner's hour-long run: its trigger is UNVERIFIED (below).

Method:

1. Start a scratch copy (`D=$(mktemp -d)`, `yard-app --data-dir "$D" &`, `P=$!`)
   and read `footprint -p $P` every 0.1 s from launch.
   Do not take `P` from `pgrep -x yard-app`: it also returns the owner's copy.
2. When the footprint jumps, take `vmmap -summary $P` repeatedly and read the line `Owned physical footprint (unmapped) (graphics)`.
3. In a second start, record a Metal System Trace from launch (`xctrace record --template 'Metal System Trace' --launch`, 45 s) and read `metal-current-allocated-size` and `metal-resource-allocations`.
   Do not read a footprint peak from a traced run: tracing alone raises the footprint to 230 MB and more.
4. In a third start under `MallocStackLogging=full`, run `malloc_history $P -highWaterMark` to see how much of the peak is malloc or `vm_allocate`.

So at least 130 MB of the peak is neither malloc nor a resource the trace lists, and a `malloc_history` call tree cannot name a caller for it.
What the trace does not list and the graphics line counts is memory the Metal driver allocates for the process and releases within seconds, in steps of up to 16 MB.
Ruled out as the cause of the launch burst: Rune's damage target, which is capped at 32 MiB on Apple Silicon (`APPLE_TBDR_RETAINED_MAX_BYTES`), and picture decoding, because the scratch copy had no posts and drew no picture.
Picture decoding is not ruled out for the owner's hour-long run.
`decode` in `pictures.rs` decodes a picture whole before `rgba` reduces it, and the app asks for a post image at up to 1200 pixels a side (`TILE_SIDE`) and for the full-size screen at up to 8192 (`FULL_SIDE`, `ui/image.rs`).
The console fits a picture to 1024 pixels a side and 512 KB, so a fitted one decodes to about 4 MB (8 MB with the copy `to_rgba8` makes).
A full-size image that is not fitted can decode to as much as 8192 × 8192 × 4 bytes, 256 MB, and no measurement covers it.
The app uses no blur or backdrop layer.

`Physical footprint (peak)` counts this driver memory.
A peak reading is therefore not a budget measure, and `app.md`'s Budget stays on the footprint at rest.

UNVERIFIED: what triggered the burst an hour into the owner's run.
The likely candidates are Metal compiling a pipeline or shader on first use (a view drawn for the first time) and a window re-show; decoding a large image (above) is a third, unmeasured.
A run with Rune's prewarm (`warm.rs`, `effect_warm.rs`) turned off would show whether the launch burst is pipeline compilation.

OPEN: if a later measurement shows the burst costs something visible, a stall or memory pressure, try a Metal binary archive or pipeline cache so the driver does not compile on first use.

## CPU and energy, at rest

Idle CPU and energy are measured with the method above; the budget is in [app.md](app.md).

## Hidden and minimised

### t-3308 release-option readings

The chief measured the lane head on the Mac (P-23221): a release build, sample data from the older test build because the showcase files were gone at this commit, a 3600 × 2260 frame, and the window open for 15 seconds first.
The footprint in MB was read before and 20 and 60 seconds after hiding or minimising.

| State | Before | 20 s | 60 s |
|---|---|---|---|
| Hidden 1 | 63.2 | 32.0 | 32.3 |
| Hidden 2 | 63.1 | 31.7 | 32.1 |
| Minimised 1 | 63.0 | 31.5 | 31.9 |
| Minimised 2 | 63.2 | 32.1 | 32.5 |
| Hidden 8 ms after forced redraw | 232.0 | 62.8 | 63.2 |
| Hidden straight after forced redraw | 232.2 | 62.9 | 63.3 |
| Hidden 8 ms after forced redraw | 232.1 | 63.1 | 63.5 |

Hidden and minimised each passed the 40 MB target in two of two ordinary runs (D-3308-1).
The separately timed forced-redraw hides missed in three of three runs, at about 63 MB, no worse than the shipped app's 62 to 64 MB; macOS kept the last frame.
How often real use hits this case was not measured, and CPU was not measured.
OPEN: a person must check hiding, minimising and restoring on the Mac before merge; the check was requested in P-23222.

### Further release-option trials, 2026-12-30

The chief's trials of the release option at five seconds (P-23166) read 30.2 to 32.4 MB at 20 seconds in 17 of 18 runs when the window had been open for 5 to 30 seconds; when it had been open for only two seconds, 4 of 6 runs did so.
The shipped app with the option off (commit `76ef0514`) did so in 0 of 6 runs.
macOS can retain the last frame shown as the window goes, mostly when this is right after drawing (P-22954), so an occasional miss remains possible.

### 2026-12-30: earlier release-option readings

Taken for t-924 by step 4 on the owner's Mac: a release build of commit `b6845e90` (main at `1dc4ffc57a07` plus one line that sets `App::release_surface_when_hidden`, after 5 seconds), Rune pin `56c687a6`, macOS 26.6.2, sample data.
One maximised window, not full screen, a 3600 × 2260 drawable, the screen unlocked.
The app did not set the option in the shipped build at the time: the build that did was for this measurement.
The footprint was read 3, 15 and 60 seconds after the window went.

| State | 3 s | 15 s | 60 s |
|---|---|---|---|
| Minimised, run 1 | 62 MB | 62 MB | 63 MB |
| Minimised, run 2 | 63 MB | 63 MB | 63 MB |
| Hidden, run 1 | 63 MB | 63 MB | 63 MB |
| Hidden, run 2 | 63 MB | 63 MB | 64 MB |

CPU was 0.02 to 0.04% on average and 0.2% at most.
The peak while shown was 201 MB.
Every run misses the 40 MB target, by about 23 MB.

- Hidden, at about 50 s, the footprint is: 31.8 MB "Owned physical footprint (unmapped)", 17 MB `MALLOC_SMALL`, 4.7 MB owned unmapped graphics, and small parts.
- At 3 s there is one mapped 31.7 MB `CAMetalLayer` drawable.
  By 15 s this last frame, 31.8 MB, is unmapped, but it is still charged to the app at 60 s.
  What holds it is not known.
  Without it the app would be at about 32 MB.
- Full screen, an earlier set on the same build: hidden 96, 64 and 65 MB, and in a second run 131, 235 and 66 MB with three drawables at 3 s and 15 s.
  These readings are rough: the Mac was in use, and was locked during the first.
  macOS does not allow a minimise in full screen.
- A redraw forced at the moment of hiding was not measured.
  The second full-screen run is the nearest reading to it.

### 2026-12-23

Measured with `--measure-state` on the installed app: main `97017afca305`, Rune `080b6271e3f0`, which holds rune#11348.
`hidden` is the whole-app hide that Command-H leaves (`app.md`, The toolkit), not a window hide.
Each row is the state after the wait shown.

| State | Wait after the state was reached | Footprint | Drawables | CPU |
|---|---|---|---|---|
| Hidden | 5 s | 101 MB | 2 × 31.7 MB | 0.18% |
| Hidden | 5 s | 69 MB | 1 × 31.7 MB | 0.09% |
| Minimised | 5 s | 73 MB | 1 × 31.7 MB | 0.16% |
| Hidden | 60 s | 66 MB | 1 × 31.7 MB | 0.13% |
| Hidden | 60 s | 68 MB | 1 × 31.7 MB | 0.15% |
| Minimised | 60 s | 69 MB | 1 × 31.7 MB | 0.12% |

- rune#11348 does not free the last drawable: a hidden app still holds one 31.7 MB drawable at 60 s.
- Minimised went from two drawables (63 MB, in the older readings below) to one on this pin, at both 5 s and 60 s.
- A second drawable can still be there 5 s after a hide (the first hidden row, 101 MB).
  How long it stays is not timed: the other 5 s hidden row has one.
- A hide during a redraw was not taken, because `--measure-state` has no such state.
  The t-1012 finding (a second drawable held when the window hides during a redraw) is not re-checked on this pin.

### Older readings, 2026-12-16 and 2026-12-18, on older Rune pins

Older, taken on 2026-12-16 (t-739) by step 4, with a release build of main at `3f065659b`, signed ad hoc, against the running console.
Window 3600 × 2260 pixels (maximised on a 16-inch Retina screen), scale 2.
Footprint read every 15 seconds for 4 minutes after the `measuring` line; CPU over 30 samples of 2 seconds.

| State | Footprint | IOSurface | CPU, average (max) |
|---|---|---|---|
| At rest, window open, the same build | 127 MB | 95 MB: three drawables of 31.7 MB | not taken |
| Hidden, a window hide (`--measure-state hidden` before t-1108) | 67 MB, reached 15 to 60 seconds after the hide | 32 MB: one drawable | 0.02% (0.1%) |
| Minimised (`--measure-state minimised`) | 99 MB, unchanged over 4 minutes | 63 MB: two drawables | 0.02% (0.1%) |

`vmmap` names each surface `CAMetalLayer Display Drawable`, 3600x2260, shared with WindowServer.
Without the surfaces both states would be about 35 MB.

The surfaces are Rune's.
Rune makes the window's `CAMetalLayer` and sets its `maximumDrawableCount` to 3 (`rune-gpu`, `metal/surface.rs`).
The app never touches the layer.
On a window hide Rune shrinks the layer's `drawableSize` to 1 × 1 (`HiddenDrawable` in `rune` `window/surface/hidden_drawable.rs`), so Core Animation drops the drawables nobody holds.
The last one presented stays, held with WindowServer.
On a minimise Rune only stops asking for drawables (`SurfaceStatus::Occluded`) and keeps two.
Command-H is not measured yet: `--measure-state hidden` became a whole-app hide in t-1108, after these runs (`app.md`, The toolkit).

Rune has an option, `App::release_gpu_when_closed`, that drops the surface, the renderer and the GPU device when the window closes or hides.
A trial build with it set reached 25 MB hidden, with no IOSurface.
It is not taken.
It does nothing on a minimise, it rebuilds the window and the device on every reopen, and no person has checked whether that return flickers.
The fix that meets the target for both states is Rune's (below).

## Step 4 on the owner's Mac

Older: taken on 2026-12-18 by step 4 on the owner's Mac (t-826, raw numbers on issue #1684), with the installed app, build 1033 (main at `a091fe22e`), signed in to its console.
Window 3600 × 2260 pixels, maximised, scale 2.
Each state ran as a scratch copy (`--data-dir` seeded with `prefs.json` and `pictures/`) beside the owner's copy.
Footprint read every 15 seconds for 1 minute, starting 60 seconds after the `measuring` line; CPU and power are the means of 30 `top` samples of 2 seconds.

| State | Footprint | IOSurface | `MALLOC_SMALL` | `heap` footprint / peak | CPU, power |
|---|---|---|---|---|---|
| Hidden, a window hide (`--measure-state hidden` before t-1108) (t-1012) | 98 MB, flat | 63 MB in 3 regions | 17 MB | 97.9 MB / 202.2 MB | 0.16%, 0.16 |
| Minimised (`--measure-state minimised`) | 98 MB, flat | 63 MB in 3 regions | 17 MB | 97.9 MB / 234.8 MB | 0.08%, 0.08 |
| Scrolling (`--measure-state scrolling`) | 262 MB, flat over the minute; 156 MB when `heap` ran about a minute later | 95 MB in 4 regions | 42 MB | 156.1 MB / 293.3 MB | 0.60%, 0.60 |

Against the budget at the time:

- Hidden is over its line: 98 MB against 80 MB, up from 67 MB in t-739.
  Its IOSurface is 63 MB, the same as minimised, so a window hide now keeps two window-sized drawables, not one.
  t-1012 found the second drawable is held inside Rune's hide path when the window hides during a redraw, so the app cannot release it; t-924 carried it to Rune.
  CPU, 0.16%, is within 0.5%.
- Minimised is within its lines: 98 MB against 120 MB, CPU 0.08% against 0.5%.
  It matches t-739 (99 MB).
- The 40 MB target for both states (Causes and targets) was not met in the earlier 2026-12-30 readings; t-3308's later ordinary runs passed, with the forced-redraw exception recorded above.
- Scrolling is recorded only; `app.md` has no line for it yet.
  CPU stayed near idle across the `top` minute, so the copy scrolled once and then sat still: these are the footprint after a scroll, not during a sustained one.
  UNVERIFIED: what the 106 MB dropped between the series and the `heap` run was.

`vmmap --summary` lists regions by type only, so the drawables show as IOSurface there, not by their `CAMetalLayer Display Drawable` name.

## Not yet measured

- OPEN: scrolling, sustained.
  Step 4's `scrolling` measures the state after one scroll (Step 4 on the owner's Mac, above); CPU and energy while a list keeps scrolling are not measured.
  A window hide and a minimise are measured.
  A Command-H key press stays OPEN until step 4 runs again on the Mac.
  The 2026-12-23 hidden rows are whole-app hides (`--measure-state hidden`, the state Command-H leaves), taken without a key press; the hidden rows of 2026-12-16 and 2026-12-18 are window hides.
  Before these flags a job could not press Command-H or Command-M: AppleScript through System Events waits on an Accessibility prompt, and `NSRunningApplication.hide()` from another process returned false.
- OPEN: sizes by owner after use.
  At launch every part is measured (t-753); after 3 h only the totals are.
  Which callers own the 128 KB+ heap nodes, and how many image pages the GPU holds, needs the same launch-time trace and malloc history taken after channels with pictures are opened.
- OPEN: after an hour of normal use (channels, threads, images open).
  This is the number that shows whether the store of posts, the image cache or the glyph atlas grows without bound.
  D-826-1 asked for it, and the 2026-12-18 run on issue #1684 has no number for it (D-826-2 lists hidden, minimised and scrolling only), so `app.md`'s 200 MB row stays provisional.
  It needs a person using the app for an hour, which no lane can do, so t-1014 takes it.
  When t-1014 has the number, record it here and judge it against that row; a number over 200 MB gets its own ticket.

Each is step 4 above, taken by the owner or by a job once a script may press keys.
The largest cause found then gets a ticket with a target, as the swap chain does below.

## Causes and targets

| Cause | At rest | Target | Ticket |
|---|---|---|---|
| Triple-buffered swap chain sized to the window | 88 MB of 121 MB; 32 MB hidden, 63 MB minimised | Release the drawable surfaces while the window is hidden or minimised; footprint hidden and minimised ≤ 40 MB | Closed by t-3308: Rune's opt-in is enabled and ordinary hidden and minimised readings passed. macOS can retain the last frame after a hide during a redraw, as the separate timed runs show |
| malloc fragmentation | 8 MB | None yet: below the budget's margin | |

Rune issues, filed after the 2026-12-18 readings: [anomalyco/rune#9606](https://github.com/anomalyco/rune/issues/9606) and [anomalyco/rune#11441](https://github.com/anomalyco/rune/issues/11441).
anomalyco/rune#11441 closed with the opt-in `App::release_surface_when_hidden`.
The swap chain row is closed on t-3308's ordinary readings, with the kept-frame exception noted above.
The drafted issue text is replaced by these links.
