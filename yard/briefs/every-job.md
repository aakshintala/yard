## Running commands

Run every command in the foreground, in one call with a timeout long enough for it to finish, and read its result in the same turn. This session runs non-interactively: a background task or monitor is stopped 10 minutes after your last turn, so never end a turn waiting on a background task or monitor.

Jobs have no GitHub sign-in: `gh` cannot fetch a run's log. Don't try `gh` or artifact downloads. Don't stop for a missing GitHub run figure or log; do the rest, measure locally before and after, and report what's missing. Stop only if no useful work is possible without it; name the run and file needed.
