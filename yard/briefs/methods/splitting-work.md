# Splitting work into tickets

1. **Read the code first.** Use the repo's own terms and follow its decisions. If a small tidy-up makes the rest easy, it is the first ticket.
2. **Cut slices, not layers.** Each ticket goes through every layer it needs, however narrowly, and can be checked on its own once merged. "The schema" and then "the screen" are layers.
3. **Size each for one build session.** Split one that needs two; join two that cannot be checked apart.
4. **Block only on what truly comes first.** Use `--blocked-by`. Tickets that merely touch the same area are not blockers, unless they would edit the same lines.
5. **Test the shaky assumptions first.** Put the tickets most likely to prove the plan wrong at the front, and name the assumption in each.
6. **One mechanical change across the whole code is the exception.** Add the new form beside the old, move the callers in batches, then delete the old form. Each batch keeps CI green and is blocked by the first step.
7. **Make "done" checkable.** Each item is something a reader can run or look at. One that rests on a doc names the doc and section. A ticket for "every X" gives the search that finds them and today's count. A diagnosis ticket says what counts as finding nothing.

Before filing, read the list as a whole: does anything in the plan have no ticket, and does any ticket serve nothing in the plan? File blockers first, so the others can name them.
