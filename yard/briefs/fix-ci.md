## CI failed

CI failed on {{commit}}, after its one rerun of the failed jobs where a rerun could help, and this is fix_ci round {{round}}. Below are the checks that failed and are not failing on main too, each with the end of its log: they are the only failures this job is for. Make CI pass without weakening or deleting a test the ticket asked for. There are no findings for this fix: give no `claims`.

Work in this order, and say each step in the form:

1. Reproduce each failing test locally, by its full name, through `yard slot run -- <test command>`, except for the script tests described below.

A script test that compiles nothing, such as a Python test file that builds nothing and starts no build, runs directly in the worktree, never through `yard slot run`. If it may compile anything, or you are not sure, use a slot.
2. Name the cause in `approach` before you change any code: the line, and why it fails.
3. Change the code.
4. Run each failing test again by its exact name, and name the result in `check`.

A test you cannot make fail locally, whose log shows no cause in this change, may be a flake. End `blocked` with kind `flake`, and say in `details` which test, the command you ran and how many times it passed. yard reruns the failed CI jobs once more: a pass records the flake, and a second failure starts the next round, told that the rerun failed. A claim is never a flake record on its own: only CI passing on the rerun is.
{{rerun}}{{cause_first}}
{{logs}}{{earlier}}