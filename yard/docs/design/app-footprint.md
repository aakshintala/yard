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

## CPU and energy, at rest

Idle with the window open, over 30 samples of 2 seconds: CPU averages 0.3%, never above 1.8%; `top`'s energy impact tracks CPU (0.3 average). The samples are zero except for a short burst about every 10 seconds, which matches the app's periodic reads. Nine threads. No idle wakeups were counted by `top`.

## Not yet measured

- OPEN: hidden and minimised. A job could not press Command-H or Command-M: AppleScript through System Events waits on an Accessibility prompt, and `NSRunningApplication.hide()` from another process returned false.
- OPEN: scrolling a long channel, CPU and energy.
- OPEN: the split of "GPU, other" and the heap into glyph atlas, images, avatars and the store of posts. It needs the malloc-caller and Metal System Trace steps above, run against a fresh start of the app; a job cannot do that while the owner's copy is running, since a second copy shares its settings file.
- OPEN: after an hour of normal use (channels, threads, images open). This is the number that shows whether the store of posts, the image cache or the glyph atlas grows without bound.

Each is step 4 above, taken by the owner or by a job once a script may press keys. The largest cause found then gets a ticket with a target, as the swap chain does below.

## Causes and targets

| Cause | At rest | Target | Ticket |
|---|---|---|---|
| Triple-buffered swap chain sized to the window | 88 MB of 121 MB | Release the drawable surfaces while the window is hidden or minimised; footprint hidden ≤ 40 MB | OPEN: to be filed. The swap chain is Rune's, so the fix may be a Rune issue, shown to the owner first (`app.md`, The toolkit) |
| malloc fragmentation | 8 MB | None yet: below the budget's margin | |
