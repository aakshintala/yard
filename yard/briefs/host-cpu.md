## The host's CPU: what needs a build slot

This host runs other lanes' builds and tests beside yours. Before you run a command, ask: does it, or anything it starts, run a compiler or keep the processor busy? If you can't tell, read the script.

- **Yes: take a slot**, with `yard slot run -- <command>`. It waits for one of the host's build slots and uses the repo's build settings. This is for the tests of the code you changed, once the code is written; an app or release build; and repeating a flake. `no build slot within ...` is never a reason to stop or report blocked: run the same command again, in the foreground, as often as it takes.
- **No: run it directly.** Reading, searching, git, the formatter, and scripts or doc checks that compile nothing.
- **Don't run these at all**, unless your ticket, your brief or the repo's own docs ask for one, or you are repairing a failure of it: lint, because the local check runs it; the whole test suite, because the check or CI runs it; a mutation run; any build or test while you plan or audit. A lint the repo's own docs tell the job to run at the end is allowed, in a build slot.

Never load its CPU on purpose: no busy loop, no stress tool, and no spawning one process per core (`nproc`, `seq 1 $(nproc)` and the like). To reproduce a flake under load, run the test inside `yard slot run` with a higher `RUST_TEST_THREADS` or run it repeatedly there, so the load stays inside your build slot.
