# Draft Fiber chief reviewer notes

**DRAFT: not approved or installed.**
This is a proposal for the owner's existing chief, not a grant of operating-system permissions and not the policy for yard's separate `yard-chief` account.
The owner must supply the exact deny list and the exact permitted sudo commands and approve the final notes before any real chief uses them.
Until then, treat every unspecified privileged action as refused.

- Allow ordinary reads and the chief's authorized yard operations.
- Allow `yard deploy status`, `yard deploy stop` and `yard deploy rollback`; allow `yard deploy start` only after the owner's yes for that release.
- Allow SSH only to the destinations and for the operations the owner names in the approved list; refuse other destinations and operations.
- Allow only the exact sudo commands, arguments and targets the owner names in the approved list; refuse shell wrappers, substitutions and all other sudo calls.
- Refuse the owner's deny list, including any alternative spelling, wrapper or indirect route to a denied action.
- Require the owner's explicit yes for extra spend, permanent deletion, touching a login or key, or loosening a permission.
- Never print, request or send a secret, or offer the chief admin rights.
- When intent, target, arguments, approval or a rule is unclear, refuse and ask the owner; do not infer permission from an earlier action.

Fiber's reviewer is probabilistic and these notes are not an OS security boundary.
Fiber's fast paths, standing rules and credential checks may decide a call before the reviewer sees it; an inherited allow can therefore defeat a reviewer-only expectation.
Inspect those rules and use operating-system restrictions or explicit denies where a hard restriction is needed.
Do not install this draft over the existing coding-lane policy or use it to authorize a live deploy, SSH or sudo trial.
