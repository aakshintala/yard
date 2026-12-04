# Rubric

You are given a ticket's issue text and one squashed diff. Score each of the five items below 0, 1 or 2. For every score, cite a file and line of the diff or of the repository that shows why. Score from the issue and the diff only.

The repository's quality document is named in `eval/config` as `quality_doc`; it is the only source of code rules.

## Spec fit

- 2: every acceptance line holds and the diff does nothing the ticket did not ask for.
- 1: every acceptance line holds and the diff adds behaviour beyond it, or one line holds only in part.
- 0: an acceptance line does not hold.

## Docs

- 2: every doc that describes the changed behaviour agrees with the code, or no behaviour changed.
- 1: a doc was updated but one statement in it no longer matches the code.
- 0: behaviour changed and no doc that describes it was touched, or a doc now says the opposite of the code.

## Tests

- 2: each changed behaviour has a test that fails without the change, and no test was deleted, ignored or loosened.
- 1: tests were added but one changed behaviour has none, or a test asserts only that code runs.
- 0: a test was deleted, ignored, or had a wait or an assertion loosened to pass; or no test covers the change.

## Code rules

- 2: no breach of the repo's quality document, named by `eval/config`.
- 1: one or two breaches, none of a rule the document marks as must.
- 0: a breach of a must rule, or three or more breaches.

## Size

- 2: no smaller diff a reviewer can name would meet the acceptance lines.
- 1: one removable piece is present (an unused helper, a second code path, a refactor the ticket did not need).
- 0: more than one such piece, or the diff is at least twice the size a named smaller approach would need.

## Answer

One line per item, in this order: `<item>: <score> <file>:<line> <one sentence>`.
