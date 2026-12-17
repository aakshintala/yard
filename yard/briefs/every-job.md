## Running commands

Run every command in the foreground, in one call with a timeout long enough for it to finish, and read its result in the same turn. This session runs non-interactively: a background task or monitor is stopped 10 minutes after your last turn, so never end a turn waiting on a background task or monitor.

## The host's CPU

This host runs other lanes' builds and tests beside yours. Never load its CPU on purpose: no busy loop, no stress tool, and no spawning one process per core (`nproc`, `seq 1 $(nproc)` and the like). To reproduce a flake under load, run the test inside `yard slot run` with a higher `RUST_TEST_THREADS` or run it repeatedly there, so the load stays inside your build slot.
