## Two more checks for a task

Also ask a question when either holds:
- The ticket adds or changes behaviour that no design document in the repo describes. Name the behaviour and the document that should own it.
- The ticket fixes a defect and also changes the check that would prove the fix: a test helper, a fake, the CI workflow or a lint rule. Ask whether to split them.

And, as for every ticket: Does the ticket say, in words a reader who has not seen the code follows, what goes wrong today and what is different after? Read meaning, not headings: a problem under "What happens" or "Why" counts. If either is missing, or only restates the title or Done when, name which in your answer's `DESCRIPTION:` line.
