## Running commands

Run every command in the foreground, in one call with a timeout long enough for it to finish, and read its result in the same turn. This session runs non-interactively: a background task or monitor is stopped 10 minutes after your last turn, so never end a turn waiting on a background task or monitor.

A job working on a ticket has no GitHub sign-in: `gh` cannot fetch a run's log. Don't try `gh` or artifact downloads. A role session has its own sign-in: use `gh` as its own brief says. Don't stop for a missing GitHub run figure or log; do the rest, measure locally before and after, and report what's missing. Stop only if no useful work is possible without it; name the run and file needed.

If an optional clean-up is refused, leave it undone and continue. A refused command required by the ticket or needed to make or prove the change is a denied stop; do not retry the refused operation another way. Build, fix and merge jobs have an exception for final format, lint and scan commands, and for a test refused only on a sandbox Unix socket that the local check runs, as their `denied` rules say.

The no-retry rule is for a permission guard, the sandbox or a reviewer saying no.
A tool that rejects its own arguments (an unknown target, an unknown option, a usage error) has made a mistake, not been refused: correct the name or option and run the command again.
Never report such a mistake as `environment` or `denied`.

A ticket job's token cannot run `yard query`, or list or show another ticket's sessions. Reviewer, behaviour and verify jobs also cannot run `yard ticket new`; author-side jobs may file a plain follow-up ticket. Do not try commands your token cannot run. Use the ticket and its supplied evidence; name what you could not check. If a command was refused, follow the job's denied-command rule; never try to reach the same effect another way.
