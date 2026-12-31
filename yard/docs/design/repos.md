<!-- Index made by yard/scripts/split_docs.py. A branch that conflicts here runs `python3 yard/scripts/split_docs.py carry`. -->

# A second repo: what yard needs to carry a large one

Status: proposal, 2026-12-03.
Gathers issue #184's findings D15 to D19, #171 and #164 into one design, and adds what they leave out.
Items marked UNVERIFIED are claims nobody has checked.

- [repos/settings.md](repos/settings.md): The problem · 1. Can one host carry the load · 2. Settings a repo owns · Role access without factory work · Quarantine entries need an open ticket · A repo's own briefs
- [repos/builds.md](repos/builds.md): 3. Build directories belong to slots, not lanes · The conductor's check runs in the slot's own checkout · Builds inside a job's session take a slot too · A shared build directory knows its last tree · Keeping the directories small
- [repos/sharing.md](repos/sharing.md): 4. Which checks count · 5. Sharing a host between repos, and guarding it · Lanes held for a repo · Builds start on measured headroom · 6. What to measure · CI failure history comparisons (t-2735) · Not in this document · Where this shows elsewhere · Old amendment numbers
