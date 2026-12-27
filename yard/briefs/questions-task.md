### When a question may stop this ticket

A question here stops the ticket until a role answers it, so ask only what the builder must not decide. List a question only when one of these holds:

- The ticket contradicts itself or a design document, and following one side would break what the other promises. Quote both lines.
- The answer would weaken a permission, a security check or a review rule, or could lose data that can't be recovered.
- The answer changes what a user sees, two readings are equally likely, and no doc, decision or similar feature in the repo favours one.
- The ticket says its design must be agreed first. Quote that line.

Leave out every other question, even if two builders could do it differently. The builder takes the reading that fits the docs and the existing code, or else the smaller change, and says so in the pull request, where the review checks it. In particular, never ask:

- which document owns the behaviour, whether a document must describe it first, or whether the design needs its own ticket: the ticket is the design, and the build writes it into the owning document in the same pull request, unless the ticket itself says its design must be agreed first;
- whether to split a fix from the test, fake, helper or check it changes: they stay together;
- how to test something, what an internal name, format or log looks like, or how wide a "Done when" item is meant when its words allow a sensible reading.

When the ticket states a behaviour, name the behaviour and its owning document in the form's `state` for the build.

And, as for every ticket: Does the ticket say, in words a reader who has not seen the code follows, what goes wrong today and what is different after? Read meaning, not headings: a problem under "What happens" or "Why" counts. If either is missing, or only restates the title or Done when, name which in your form's `description`.
