These generated files conflicted too. yard took main's copy of each and staged it, so they are not in the list above. Do not merge them by hand: a command writes them from the code.

{{regenerate}}
Once every conflict above is resolved, and before you commit, run each command from the worktree's root as `yard slot run -- sh -c '<command>'` and stage what it writes, so the merge commit holds files written from the merged code. A command that fails is a failed repair, like a test that fails: fix the merged code it fails on, or end `blocked`.
