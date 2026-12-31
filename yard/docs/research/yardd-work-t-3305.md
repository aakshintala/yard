# What keeping yardd's work history costs (t-3305)

The history is described in `docs/contracts.md` (What `yardd` was doing).

From `yard/`:

```sh
yard slot run -- cargo test --lib -- measure_what_noting_costs --ignored --nocapture
```

The test runs real `Dispatcher::tick` calls on the test rig, twice over 500 ticks, and a test-only timer in `src/service/work_log.rs` adds up every span's start and end and the tick's save.

Output on 2026-12-31, a debug build on the box:

```text
run 1: tick 7.813108ms, of it noting and save 1457 us over 44 spans
run 2: tick 9.464335ms, of it noting and save 1752 us over 44 spans
per request: 34433 ns
```

So noting added about 1.5 to 1.8 ms to a tick, the save included, and about 34 us to a request.

The rig's queue is empty, so no dispatcher pass runs in these ticks.
The timer leaves out building a step's name.
A release build and the live service were not measured.
