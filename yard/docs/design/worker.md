<!-- Index made by yard/scripts/split_docs.py. A branch that conflicts here runs `python3 yard/scripts/split_docs.py carry`. -->

# Design: the yard worker

Status: proposal, 2026-12-02.
Makes spec 4.9 real.

Planned again since 2026-12-30: updating from public releases (section 9a) is for anyone to use, on Ubuntu first.
What is built stays true.

- [worker/transport.md](worker/transport.md): The problem · The shape · Git durability and bare-store repair · Role machines — decided, not built (t-2809) · 1. Transport · 2. Messages
- [worker/recovery.md](worker/recovery.md): 3. Worktrees, clones, git and GitHub · 4. Output and findings · Bounded helper output transfer · 5. Recovery
- [worker/capacity.md](worker/capacity.md): 6. Lane cap and build slots per host · 6a. A cap on jobs, beside the cap on lanes · A ticket waiting on GitHub's checks · A ticket held at its merge · 6b. Why a ticket waited · 6c. Test threads per job · 6d. A build or fix job tests its own change
- [worker/linux.md](worker/linux.md): 7. Linux pieces · 8. A single-host install keeps working
- [worker/deploying.md](worker/deploying.md): 9. A job keeps the tools it started with · 9a. Deploying yardd and workers · The chief deploys · On a Mac that is yardd's host · Owner's steps · Old amendment numbers
