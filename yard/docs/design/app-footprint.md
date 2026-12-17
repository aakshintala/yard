# The Mac app's memory, CPU and energy

Status: first measurement, 2026-12-13. The memory and idle-CPU budget it sets is in `app.md`, Budget. Items marked UNVERIFIED are claims nobody has checked; OPEN marks a measurement not yet taken.

## How to measure

Every step runs from a terminal on the Mac with no extra permission, against the installed app (`/Applications/Yard.app`) signed in to the running console. Write the output under `$TMPDIR`, never in the repo.

1. Quit the app, then start it: `open -a /Applications/Yard.app`. Wait 60 seconds for the first reads to land.
2. Note the window's size: `window.size` in `~/Library/Application Support/dev.yard.app/prefs.json`, in pixels. The largest part of the footprint scales with it.
3. Take a snapshot. `P` is the pid of the copy you measure: with the installed app running alone, `P=$(pgrep -x yard-app)`; with a second copy beside it (step 4), the pid captured when you launched that copy, since `pgrep` would return both:
   - `footprint -p $P`: the physical footprint by category. This is the number Activity Monitor's Memory column shows.
   - `vmmap --summary $P`: the same by region, with resident and swapped sizes.
   - `heap -s $P`: the live malloc heap, its node count and fragmentation.
   - `ps -o rss,%cpu,time -p $P`: resident size.
   - `top -l 31 -s 2 -pid $P -stats pid,cpu,power,idlew,mem,threads`: CPU and energy impact, every 2 seconds for a minute. Drop the first sample (it has no interval) and average the rest.
4. Repeat step 3 in each state, with a copy that puts itself there (`app.md`, The toolkit), so no key press and no Accessibility permission is needed. Seed a scratch directory with the console's address and start one copy per state, beside the owner's copy:
   ```sh
   D=$(mktemp -d); cp ~/Library/Application\ Support/dev.yard.app/prefs.json "$D/"
   /Applications/Yard.app/Contents/MacOS/yard-app --data-dir "$D" --measure-state hidden 2> "$TMPDIR/state.log" &
   P=$!
   ```
   Wait for `yard-app: measuring hidden` in `$TMPDIR/state.log`, then run step 3 with the `$P` you captured at launch (skip its `pgrep`), and `kill $P` when done. Do the same with `minimised` and `scrolling`. `hidden` is a window hide, not Command-H, until Rune has a whole-app hide (`app.md`, The toolkit), so it does not measure the state a user's Command-H leaves. `scrolling` exits 3 with `measuring scrolling: unavailable, no list scrolls` when no channel's list scrolls: measure against a console with a long channel. Energy is `top`'s power column, which needs no sudo. The hour of normal use still needs a person.

For where malloc memory goes by caller, quit the app and start it with stack logging on, so every allocation from launch carries its stack: `MallocStackLogging=full /Applications/Yard.app/Contents/MacOS/yard-app &`. Then, with `P=$(pgrep -x yard-app)`:

- `malloc_history $P -callTree -invert -consolidateAllBySymbol > $TMPDIR/callers.txt`: live bytes by calling function, largest first. (`-invert` puts the allocating function at the top; `-highWaterMark` shows the peak instead of now.)
- `heap $P --addresses=all > $TMPDIR/addrs.txt` lists live objects by address and size; `malloc_history $P <address>` then gives the stack that allocated one.

Both commands were run against a test process started with `MallocStackLogging=full`, where `malloc_history -callTree` showed the allocating callers with their byte totals. They have not yet been run against the app; UNVERIFIED: that the app's own signing lets them attach (`heap` printed its readonly-memory notice against a system binary, and the installed app's `heap -s` works). `MallocStackLogging=1` is the lite mode: it records no stacks for what was allocated before it started and cannot show the high-water mark, so use `full`.

For GPU memory by resource (glyph atlas, images, avatars), record in Instruments' Metal System Trace, with the output kept out of the checkout. Attaching works with no sudo and no Accessibility: `xctrace record --template 'Metal System Trace' --attach $P --time-limit 5s --output "$TMPDIR/metal.trace"`, then `xctrace export --input "$TMPDIR/metal.trace" --xpath '/trace-toc/run[1]/data/table[@schema="metal-resource-allocations"]'`. Measured: an attach to a running app leaves that table and `metal-current-allocated-size` empty (the trace records only allocations made while it runs), and `metal-object-label` holds command buffers and system heaps, not the app's textures. The per-resource list needs `--launch` on a fresh start of the app (t-753).

## At rest, window open

Build 711 (commit `7fa2fa1431fb`, three app commits behind main on the day). Window 3534 × 2118 pixels (a Retina window filling most of a 16-inch screen), scale 2, Home open, signed in.

| Measure | Value |
|---|---|
| Physical footprint | 121 MB |
| Peak footprint during start | 259 MB |
| Resident (RSS) | 32 MB; the rest of the footprint is compressed or swapped out (vmmap: 114 MB swapped of 258 MB writable) |

The footprint by category:

| Category | Size | What it is |
|---|---|---|
| IOSurface, 7 regions | 88 MB | The window's drawing surfaces. One surface at this size is 3534 × 2118 × 4 bytes = 29.9 MB, so 88 MB is three: a triple-buffered swap chain. It scales with the window's pixel area, not with what the app shows |
| malloc (`MALLOC_SMALL`, `TINY`, metadata) | 17 MB | The app's own heap. `heap` finds 9 MB live in 38,464 nodes; the other 8 MB is fragmentation (49%) |
| GPU, other (`IOAccelerator`, owned graphics) | 8 MB | Textures and buffers: the glyph atlas and decoded images live here |
| Binary and libraries (`__DATA*`, `__AUTH*`) | 4 MB | Dirty pages of the loaded code |
| The rest | 4 MB | Stacks, page table, Core Animation, Core UI |

Clean memory (the binary's `__TEXT`, 14 MB, and mapped files, 4 MB) is not counted in the footprint: the system drops it at no cost.

So the store of posts read, avatars and the glyph atlas together are under 25 MB at rest. Three quarters of the footprint is the swap chain. The 150 MB the owner saw is consistent with this plus a few screens' images; it does not point at a leak. Hidden, one surface stays; minimised, two do (Hidden and minimised, below).

The 259 MB peak at start is transient; what holds it (UNVERIFIED: the first frames at full size before the swap chain settles, or decoding pictures) needs a run under Allocations.

## The heap and the GPU memory by part

Taken with `footprint`, `vmmap` and `heap` from a terminal, no extra permission, on the installed build 711 after 2 h 53 min of normal use, window open (footprint 143 MB, the same window size). The figures that are measured are marked so; the rest are bounds from the code.

| Part | Size | How known |
|---|---|---|
| Avatars | at most 0.2 MB | Measured: one picture is kept on disk (91 KB), in `pictures/` beside the settings file. The code decodes each to at most 144 × 144 pixels (`pictures.rs`, `DRAWN_SIDE`), 83 KB as RGBA, plus the same again on the GPU. Each role added is about 0.17 MB |
| Store of posts read, and the rest of the Rust heap | at most 14.9 MB live | Measured: `heap -s` finds 62,916 live nodes for 14.9 MB in the app's malloc zone. 61,700 of them are under 1 KB (4.8 MB, mostly 16 to 64 bytes: the size of a post's fields), 841 are 1 to 4 KB (1.4 MB), 362 are 4 to 128 KB (4.2 MB) and 13 are 128 KB or more (4.1 MB; the largest is 1.5 MB). UNVERIFIED: that the small nodes are the posts; a count of posts read, set against 4.8 MB, would show it |
| Glyph atlas, CPU copy | inside the 13 + 362 larger nodes | From Rune's source (pinned commit): a page is 2048 × 2048 one-byte pixels (4 MiB), its CPU copy starting at 256 KiB and doubling its rows as it fills. UNVERIFIED: which nodes they are |
| Heap fragmentation | 19.5 MB | Measured: the zone holds 77.6 MB of address space and 33 MB of it dirty (`MALLOC_SMALL`), for 14.9 MB live: 19% of capacity in use. This is where the heap grew since a fresh start, 17 MB to 33 MB: live data went from 9 MB to 14.9 MB and the other 11 MB is free space the allocator has not returned |
| GPU memory, all parts | 12.1 MB | Measured: `IOAccelerator` dirty 3.4 MB plus 8.7 MB of graphics memory owned by the app but not mapped into it. `vmmap` does not say which texture a region is; its largest mapped region is 2.1 MB (2112 KB) |
|  of which glyph atlas, GPU | 2.0 MB, up to 4 MB | From Rune's source (pinned commit): page 0 is pre-sized to 2048 × 1024 one-byte pixels (2.0 MiB) and grows to 2048 × 2048 (4 MiB). The 2112 KB region is the nearest match. UNVERIFIED: that it is the atlas |
|  of which image atlas (avatars included) | 0 to 8 MB | From Rune's source: a page is 1024 × 1024 four-byte pixels (4 MiB), up to 10 pages. What is left of the 12.1 MB after the glyph atlas is 10.1 MB, which holds two pages at most. Avatars are 83 KB decoded, so they take no page of their own. UNVERIFIED: how many pages are allocated |
|  of which buffers, render targets, other | the rest, 0 to 10 MB | Not measured: the difference between 12.1 MB and the two rows above, which cannot be told apart from an extra image page without the per-resource list (t-753) |

What this changes: the growth from 121 MB at a fresh start to 143 MB after three hours is mostly free heap (fragmentation), not posts or pictures. Live data grew by about 6 MB. A budget on the footprint at an hour needs to allow for it; the next measurement is whether the zone keeps growing over a day.

## The heap by caller, an hour after start

Taken on 2026-12-13 from a copy of the app started with `MallocStackLogging=lite`, one hour after start (t-754). The window was made a little larger during the hour, which is why IOSurface is 95 MB, not 88 MB. Commands: `footprint -p $P` and `heap -s --sortBySize $P`.

| Measure | Value |
|---|---|
| Physical footprint | 166 MB (peak 356 MB) |
| IOSurface | 95 MB in 7 regions |
| `IOAccelerator` (graphics) | 3.4 MB |
| `MALLOC_SMALL` dirty | 33 MB |
| Live heap | 13.3 MB in 57,848 nodes |

The live heap after an hour (13.3 MB) is smaller than after three hours of the earlier build (14.9 MB), while the malloc zone holds 33 MB dirty. So the heap's growth is free space the allocator keeps, not live objects: this hour shows no leak.

The largest live callers:

| Caller | Live |
|---|---|
| Rune, vector growth (`rune` `RawVec` grow) | 0.9 MB |
| Objective-C method caches | 0.76 MB |
| `ureq` response buffers | 0.59 MB |
| `rune_text` vectors | 0.80 MB in two sites |
| `CFString` | 0.43 MB |
| Rune's frame tables (`shrink_frame_tables`) | 0.41 MB |
| Swift metadata | 0.37 MB |
| Glyph cache entries (`rune_text` `glyph_cache`) | 0.18 MB |

No caller holds more than 1 MB. UNVERIFIED: how much the app was used in that hour; a day-long reading is still the test of whether the zone keeps growing.

## CPU and energy, at rest

Idle with the window open, over 30 samples of 2 seconds: CPU averages 0.3%, never above 1.8%; `top`'s energy impact tracks CPU (0.3 average). The samples are zero except for a short burst about every 10 seconds, which matches the app's periodic reads. Nine threads. No idle wakeups were counted by `top`.

## Hidden and minimised

Taken on 2026-12-16 (t-739) by step 4, with a release build of main at `3f065659b`, signed ad hoc, against the running console. Window 3600 × 2260 pixels (maximised on a 16-inch Retina screen), scale 2. Footprint read every 15 seconds for 4 minutes after the `measuring` line; CPU over 30 samples of 2 seconds.

| State | Footprint | IOSurface | CPU, average (max) |
|---|---|---|---|
| At rest, window open, the same build | 127 MB | 95 MB: three drawables of 31.7 MB | not taken |
| Hidden, a window hide (`--measure-state hidden`) | 67 MB, reached 15 to 60 seconds after the hide | 32 MB: one drawable | 0.02% (0.1%) |
| Minimised (`--measure-state minimised`) | 99 MB, unchanged over 4 minutes | 63 MB: two drawables | 0.02% (0.1%) |

`vmmap` names each surface `CAMetalLayer Display Drawable`, 3600x2260, shared with WindowServer. Without the surfaces both states would be about 35 MB.

The surfaces are Rune's. Rune makes the window's `CAMetalLayer` and sets its `maximumDrawableCount` to 3 (`rune-gpu`, `metal/surface.rs`). The app never touches the layer. On a window hide Rune shrinks the layer's `drawableSize` to 1 × 1 (`HiddenDrawable` in `rune` `window/surface/hidden_drawable.rs`), so Core Animation drops the drawables nobody holds. The last one presented stays, held with WindowServer. On a minimise Rune only stops asking for drawables (`SurfaceStatus::Occluded`) and keeps two. Command-H is not measured: Rune has no whole-app hide (`app.md`, The toolkit).

Rune has an option, `App::release_gpu_when_closed`, that drops the surface, the renderer and the GPU device when the window closes or hides. A trial build with it set reached 25 MB hidden, with no IOSurface. It is not taken. It does nothing on a minimise, it rebuilds the window and the device on every reopen, and no person has checked whether that return flickers. The fix that meets the target for both states is Rune's (below).

## Not yet measured

- OPEN: scrolling: footprint, CPU and energy; t-826 records it on the Mac. A window hide and a minimise are measured (Hidden and minimised, above). Command-H stays OPEN until Rune has a whole-app hide: `--measure-state hidden` measures a window hide, not Command-H. Before these flags a job could not press Command-H or Command-M: AppleScript through System Events waits on an Accessibility prompt, and `NSRunningApplication.hide()` from another process returned false.
- OPEN, t-753: measured sizes by owner. The tables above give measured totals and bounds from the code: the GPU memory, the heap by node size, avatars. What an attach cannot show is which texture or which caller owns a block: the per-resource trace and the malloc-caller history need a fresh start of the app, which a job could not do while the owner's copy is running, as a second copy shared its settings file; `--data-dir` now gives a copy its own (t-763).
- OPEN: after an hour of normal use (channels, threads, images open). This is the number that shows whether the store of posts, the image cache or the glyph atlas grows without bound.

Each is step 4 above, taken by the owner or by a job once a script may press keys. The largest cause found then gets a ticket with a target, as the swap chain does below.

## Causes and targets

| Cause | At rest | Target | Ticket |
|---|---|---|---|
| Triple-buffered swap chain sized to the window | 88 MB of 121 MB; 32 MB hidden, 63 MB minimised | Release the drawable surfaces while the window is hidden or minimised; footprint hidden and minimised ≤ 40 MB | Measured in t-739: the swap chain is Rune's. The fix is the Rune issue below; t-924 meets the target once Rune ships it |
| malloc fragmentation | 8 MB | None yet: below the budget's margin | |

Rune issue for the owner to read before it goes out (not filed; design shows it to the owner and files it, and t-924 links it). Title: "Release a hidden or minimised macOS window's drawables". Body: "A window's `CAMetalLayer` holds three drawables at its full pixel size (`maximumDrawableCount` 3, set in `rune-gpu` `metal/surface.rs`). For a window of 3600 × 2260 pixels that is 95 MB of a 127 MB app. When the window hides, Rune shrinks `drawableSize` to 1 × 1 (`HiddenDrawable`), and Core Animation drops two of them, but the last one presented stays, shared with WindowServer: 32 MB, and the app holds 67 MB hidden. When the window is minimised, Rune keeps the layer as it is and two drawables stay: 63 MB, 99 MB in all, unchanged after 4 minutes. Measured with `footprint -p` and `vmmap`, which names each one `CAMetalLayer Display Drawable`, 3600x2260. Without them the app would hold about 35 MB in either state. `App::release_gpu_when_closed` reaches 25 MB hidden, but it rebuilds the window and the GPU device on every reopen and does nothing on a minimise. Ask: while a window is hidden or minimised, let the layer hold no window-sized drawable (on hide and on minimise; for example by also clearing the layer's `contents`, or unconfiguring the surface while keeping the window and the device), and restore the size before the next show so the first frame back is drawn at full size with no flicker. On by default or an `App` option, either serves." OPEN until filed.
