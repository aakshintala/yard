# Deciding the shape of code

Aim for a lot of behaviour behind a small interface. The interface is everything a caller must know: arguments, ordering rules, error cases, settings and speed, not only the types.

- **Count what a caller must learn.** Can there be fewer methods or simpler arguments? Can more be handled inside?
- **Imagine deleting it.** If the complexity vanishes, it only passed calls on: remove it. If the complexity turns up in every caller, it earns its place.
- **Test through the interface callers use.** Needing to test past it means the shape is wrong.
- **One implementation is not a reason for an extension point.** Two are.
- **Give each piece of state one writer.** Reach for a lock only when two writers cannot be avoided.
- **Make operations safe to repeat**, so a retry, a replay or a restart costs nothing.
- **Take dependencies as arguments, and return results** rather than changing things elsewhere.
- **Keep a change in one place.** If one rule must be edited in several files, the split is wrong.

For an interface that will be costly to change, sketch two that really differ, and compare them on what callers must learn, where a later change would land, and how each is tested. Record the choice and what you rejected as a decision.
