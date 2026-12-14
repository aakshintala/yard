# The Mac app's memory, CPU and energy

Status: first measurement, 2026-12-13. The memory and idle-CPU budget it sets is in `app.md`, Budget. Items marked UNVERIFIED are claims nobody has checked; OPEN marks a measurement not yet taken.

## How to measure

Every step runs from a terminal on the Mac with no extra permission, against the installed app (`/Applications/Yard.app`) signed in to the running console. Write the output under `$TMPDIR`, never in the repo.

1. Quit the app, then start it: `open -a /Applications/Yard.app`. Wait 60 seconds for the first reads to land.
2. Note the window's size: `window.size` in `~/Library/Application Support/dev.yard.app/prefs.json`, in pixels. The largest part of the footprint scales with it.
3. Take a snapshot, with `P=$(pgrep -x yard-app)`:
   - `footprint -p $P`: the physical footprint by category. This is the number Activity Monitor's Memory column shows.
   - `vmmap --summary $P`: the same by region, with resident and swapped sizes.
   - `heap -s $P`: the live malloc heap, its node count and fragmentation.
   - `ps -o rss,%cpu,time -p $P`: resident size.
   - `top -l 31 -s 2 -pid $P -stats pid,cpu,power,idlew,mem,threads`: CPU and energy impact, every 2 seconds for a minute. Drop the first sample (it has no interval) and average the rest.
4. Repeat step 3 with the window hidden (Command-H), minimised (Command-M), while scrolling a long channel from its foot to its top, and after an hour of normal use. These states need a hand on the keyboard, or Accessibility permission for a script to press the keys, which a job does not have.

For where malloc memory goes by caller, quit the app and start it with stack logging on, so every allocation from launch carries its stack: `MallocStackLogging=full /Applications/Yard.app/Contents/MacOS/yard-app &`. Then, with `P=$(pgrep -x yard-app)`:

- `malloc_history $P -callTree -invert -consolidateAllBySymbol > $TMPDIR/callers.txt`: live bytes by calling function, largest first. (`-invert` puts the allocating function at the top; `-highWaterMark` shows the peak instead of now.)
- `heap $P --addresses=all > $TMPDIR/addrs.txt` lists live objects by address and size; `malloc_history $P <address>` then gives the stack that allocated one.

Both commands were run against a test process started with `MallocStackLogging=full`, where `malloc_history -callTree` showed the allocating callers with their byte totals. They have not yet been run against the app; UNVERIFIED: that the app's own signing lets them attach (`heap` printed its readonly-memory notice against a system binary, and the installed app's `heap -s` works). `MallocStackLogging=1` is the lite mode: it records no stacks for what was allocated before it started and cannot show the high-water mark, so use `full`.

For GPU memory by resource (glyph atlas, images, avatars), record in Instruments' Metal System Trace, with the output kept out of the checkout: `xctrace record --template 'Metal System Trace' --attach $P --time-limit 30s --output "$TMPDIR/metal.trace"`, then open the trace and read its resource list. UNVERIFIED: the trace's resource list names the atlas apart from images; until it has been taken, the category table below holds them together as "GPU, other".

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

So the store of posts read, avatars and the glyph atlas together are under 25 MB at rest. Three quarters of the footprint is the swap chain. The 150 MB the owner saw is consistent with this plus a few screens' images; it does not point at a leak. UNVERIFIED: that the swap chain stays three surfaces while the window is hidden or minimised.

The 259 MB peak at start is transient; what holds it (UNVERIFIED: the first frames at full size before the swap chain settles, or decoding pictures) needs a run under Allocations.

## The heap and the GPU memory by part

Taken with `footprint`, `vmmap` and `heap` from a terminal, no extra permission, on the installed build 711 after 2 h 53 min of normal use, window open (footprint 143 MB, the same window size). The figures that are measured are marked so; the rest are bounds from the code.

| Part | Size | How known |
|---|---|---|
| Avatars | at most 0.2 MB | Measured: one picture is kept on disk (91 KB), in `pictures/` beside the settings file. The code decodes each to at most 144 × 144 pixels (`pictures.rs`, `DRAWN_SIDE`), 83 KB as RGBA, plus the same again on the GPU. Each role added is about 0.17 MB |
| Store of posts read, and the rest of the Rust heap | at most 14.9 MB live | Measured: `heap -s` finds 62,916 live nodes for 14.9 MB in the app's malloc zone. 61,700 of them are under 1 KB (4.8 MB, mostly 16 to 64 bytes: the size of a post's fields), 841 are 1 to 4 KB (1.4 MB), 362 are 4 to 128 KB (4.2 MB) and 13 are 128 KB or more (4.1 MB; the largest is 1.5 MB). UNVERIFIED: that the small nodes are the posts; a count of posts read, set against 4.8 MB, would show it |
| Glyph atlas, CPU copy | inside the 13 + 362 larger nodes | From Rune's source (pinned commit): a page is 2048 × 2048 one-byte pixels (4 MiB), its CPU copy starting at 256 KiB and doubling its rows as it fills. UNVERIFIED: which nodes they are |
| Heap fragmentation | 19.5 MB | Measured: the zone holds 77.6 MB of address space and 33 MB of it dirty (`MALLOC_SMALL`), for 14.9 MB live: 19% of capacity in use. This is where the heap grew since a fresh start, 17 MB to 33 MB: live data went from 9 MB to 14.9 MB and the other 11 MB is free space the allocator has not returned |
| GPU memory: glyph atlas pages, image textures, buffers | 12 MB at most, together | Measured: `IOAccelerator` dirty 3.4 MB plus 8.7 MB of graphics memory owned by the app but not mapped into it. `vmmap` does not say which texture a region is; its largest mapped region is 2.1 MB (2112 KB, equal to 2048 × 1056 one-byte pixels, UNVERIFIED as an atlas page). Splitting these takes the Metal System Trace step |

What this changes: the growth from 121 MB at a fresh start to 143 MB after three hours is mostly free heap (fragmentation), not posts or pictures. Live data grew by about 6 MB. A budget on the footprint at an hour needs to allow for it; the next measurement is whether the zone keeps growing over a day.

## CPU and energy, at rest

Idle with the window open, over 30 samples of 2 seconds: CPU averages 0.3%, never above 1.8%; `top`'s energy impact tracks CPU (0.3 average). The samples are zero except for a short burst about every 10 seconds, which matches the app's periodic reads. Nine threads. No idle wakeups were counted by `top`.

## Not yet measured

- OPEN, t-743: hidden and minimised. A job could not press Command-H or Command-M: AppleScript through System Events waits on an Accessibility prompt, and `NSRunningApplication.hide()` from another process returned false.
- OPEN, t-743: scrolling a long channel, CPU and energy.
- OPEN: the exact split of the heap and of "GPU, other" by owner (glyph atlas, images, avatars, store of posts). The next section bounds each from `vmmap` and `heap`; naming the allocating code needs the malloc-caller and Metal System Trace steps above, run against a fresh start of the app, which a job cannot do while the owner's copy is running (a second copy shares its settings file).
- OPEN, t-743: after an hour of normal use (channels, threads, images open). This is the number that shows whether the store of posts, the image cache or the glyph atlas grows without bound.

Each is step 4 above, taken by the owner or by a job once a script may press keys. The largest cause found then gets a ticket with a target, as the swap chain does below.

## Causes and targets

| Cause | At rest | Target | Ticket |
|---|---|---|---|
| Triple-buffered swap chain sized to the window | 88 MB of 121 MB | Release the drawable surfaces while the window is hidden or minimised; footprint hidden ≤ 40 MB | t-739. The swap chain is Rune's, so the fix may be a Rune issue, shown to the owner first (`app.md`, The toolkit) |
| malloc fragmentation | 8 MB | None yet: below the budget's margin | |
