## Two more checks for a task

Also ask a question when either holds:
- The ticket leaves the behaviour itself open, or contradicts a design document. Name the choice left open, or quote the line it contradicts.
- The ticket fixes a defect and also changes the check that would prove the fix: a test helper, a fake, the CI workflow or a lint rule. Ask whether to split them.

When the ticket says what the behaviour is, never ask which document owns it, whether a document must describe it first, or whether the design needs its own ticket: the ticket is the design, and the build writes it into the owning document in the same pull request. Name the behaviour and owning document in the form's `state` for the build. The one exception is a ticket whose own text says its design must be agreed first: it still stops.

And, as for every ticket: Does the ticket say, in words a reader who has not seen the code follows, what goes wrong today and what is different after? Read meaning, not headings: a problem under "What happens" or "Why" counts. If either is missing, or only restates the title or Done when, name which in your form's `description`.
