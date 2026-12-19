## Generated files in the merge

A merge's conflict may include generated files. yard takes main's copy of each and stages it, so it is not among the conflicted files; "The conflict" names it with the command that writes it. Do not merge such a file by hand: a command writes it from the code.

Once every conflict is resolved, and before you commit, run each of those commands from the worktree's root as `yard slot run -- sh -c '<command>'` and stage what it writes, so the merge commit holds files written from the merged code. A command that fails is a failed repair, like a test that fails: fix the merged code it fails on, or end `blocked`.

## The generated files

These generated files conflicted too. yard took main's copy of each and staged it:

{{regenerate}}
