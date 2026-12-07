# Design on paper: a Work OS on yard's coordination layer

Status: a paper exercise. Nothing here is built, and this document files no tickets. It tests one claim: that yard is two things, a coordination layer any domain can use and a factory app for writing software, and that a second app can be written against the first with no change to it. Every place the Work OS needs something the coordination layer does not give is listed in section 7. That list is the input to deciding where coordination is built next.

## 1. The two halves of yard

| Coordination (any domain) | The factory app (writing software) |
|---|---|
| The board: threads, posts, tags and copies, who owes a reply, question cards and the owner's answers (console-api.md, console-cards.md) | Tickets, their kinds and tiers, and the pipeline of steps: build, review, verify, merge (pipeline.md) |
| Roles: charters, areas, `## May decide`, the keep list, sessions that keep their context, the journal (roles.md) | GitHub sync, issues and pull requests (repos.md, move.md) |
| Decisions: minor and major, ratification, the record of who decided what (roles.md section 2b) | Worktrees, checks and their receipts, CI (pipeline.md section 5, worker.md) |
| Waking a role: on a post, on a condition, on the clock | Hosts, lanes, job slots and build caches (worker.md, order.md) |
| Identities and tokens; the owner's passkey (identities.md) | Park reasons and their routing (parks.md) |
| Spend limits and session logs (roles.md section 6, harness.md) | Review rounds and findings (review-rounds.md) |
| The self-improvement run (roles.md section 4) | Models per pipeline step (models.md) |
| The console and the phone app as the owner's place to read and answer (console-api.md, app.md) | |

The left column holds about the parts a Work OS needs. The right column is what it replaces with its own.

## 2. What a Work OS is for

"Work" here means any kind: a job, a house to keep up, a family's admin. Sections 2 to 6 take one case, one person's work in a job that is not writing code; section 6a takes a second, an assistant two people share. The first case is one person's work: mail and chat that ask for things, meetings, documents to write and review, commitments to other people, projects that run for months, and recurring duties such as a weekly report. Today the person is the only thing that holds all of it. The Work OS holds it with roles, and asks the person only for what needs them.

What it does, by example:

- A request arrives by mail: "can you review the plan by Thursday". A role makes it a piece of work with a due date, drafts the reply that accepts it, and asks the owner before sending.
- Thursday morning the piece of work is not done. A role posts in its thread with the document's open comments and a draft of the review.
- Before each meeting, a role posts what the meeting is about, what was decided last time and what the owner owes the people in it.
- Every Friday a role drafts the weekly report from the week's closed work and posts it for the owner to edit and send.
- A message from someone outside the team asks for a document. A role asks the owner whether it may be shared, every time.

## 3. The app in four parts

An app gives the coordination layer four things and nothing else.

### 3.1 Kinds of work

| Kind | States | Done when |
|---|---|---|
| Request | new, accepted, waiting on someone, done, declined | The reply that closes it is sent, or the owner closes it |
| Commitment | open, at risk, done, dropped | Its due date passes with the owner's mark, or its check holds (below) |
| Meeting | upcoming, prepared, held, followed up | The follow-up post is sent |
| Document | drafting, in review, final | The owner marks it final |
| Project | open, closed | The owner closes it. It holds the other kinds as its pieces |
| Recurring duty | (none: each run is a Commitment) | Each run's Commitment is done |

A kind names its states and its check. A check is a rule the app gives that a piece of work must pass before it closes: "a sent reply exists in the thread", "the document's state in the docs system is final". The factory's check is CI and review; the rule that work cannot close until its check holds is the platform's.

### 3.2 Connectors

| Connector | Brings in | Does |
|---|---|---|
| Mail | A new message to the owner, a reply in a thread the Work OS follows | Draft, send (behind approval), label |
| Calendar | An upcoming meeting, a change, an invitation | Accept, decline, propose a time (behind approval) |
| Chat | A direct message or a mention of the owner | Draft, send (behind approval) |
| Documents | A comment on a document the owner owns or reviews; a state change | Read, comment, draft (behind approval) |
| Tracker | A task assigned to the owner in the team's tracker | Read; update its status (behind approval) |

A connector does two things: it turns an outside event into a post on the board, on the thread of the piece of work it belongs to or as a new one for triage; and it gives roles tools to act outside. The tools are Fiber's (an extension or an MCP server). Turning events into posts is the part the coordination layer has no place for today (section 7, gap 1).

### 3.3 Roles

| Role | Standing duty | May decide alone | Asks the owner |
|---|---|---|---|
| Chief of staff (triage) | Reads every incoming post, makes or files the piece of work, sets due dates | Filing, due dates the sender gave, declining spam | Accepting or declining a request; any due date it invents |
| Scheduler | Meetings: preparation, follow-up, conflicts | Preparing notes; proposing times inside the team | Accepting, declining or moving a meeting |
| Writer | Drafts replies, reviews, the weekly report | Drafts; a reply in a thread where the owner turned on "may reply" (section 3.4) | Every other send, and every comment outside a "may comment" grant |
| Keeper | Watches commitments and the weekly duties; flags what is at risk | Marking at risk; reminders | Dropping a commitment |

The owner's keep list for this app: sending anything to anyone, except a reply inside the owner's team in a thread where the owner turned on "may reply", or a comment on a team document where the owner turned on "may comment" (a standing grant the owner gives and can take back, recorded as an answer of theirs), accepting or declining for the owner, sharing a document, anything that spends money, and any message to someone outside the owner's team.

### 3.4 Permission rules

The factory's rules are per command: a role may run `yard ticket edit`, may not merge past red CI. A Work OS needs rules per kind of action and per recipient:

| Action | Inside the owner's team | Outside |
|---|---|---|
| Send a reply in an existing thread, whoever started it | Ask first, unless the owner turned on "may reply" for that thread | Ask first, always |
| Send a new message | Ask first | Ask first |
| Accept a meeting | Ask first | Ask first |
| Share a document | Ask first | Ask first, and the card names every recipient |
| Comment on a document | Ask first, unless the owner turned on "may comment" for that document | Ask first |

Each "ask first" is a question card that carries the exact text and recipients, with Send, Edit and Don't send.

## 4. What it uses from coordination, unchanged

- Threads, one per piece of work; tags and copies; who owes a reply.
- Question cards and the owner's answers, recorded with who answered and when.
- Charters with `## May decide` and the keep list; the record of decisions.
- Sessions that keep a role's context across days, and the journal for its commitments.
- Waking a role on a post, and on the clock for the weekly duty.
- Spend limits per role and per day.
- The console and the phone app, with notifications for what needs the owner.

## 5. What it does not use

The ticket pipeline, GitHub sync, worktrees, checks run on a host, lanes, review rounds and park reasons. None of these is replaced by a Work OS version: a request needs no build step. The parts of coordination that today refer to tickets by name (a thread's link to its ticket, the `ticket` field of a post, park cards) are the factory's use of a piece of work, and the Work OS uses a piece of work directly (section 7, gap 2).

## 6. A separate deployment

A Work OS holds an employer's data. It runs as its own deployment: its own store, its own keys, its own models (at API rates, so on Fiber rather than a subscription harness), with nothing shared with the factory's deployment. The coordination layer must therefore run more than once on one machine, with nothing that assumes one deployment per user: no fixed socket path, no fixed state directory, no fixed port (gap 5).

## 6a. A second case: an assistant two people share

Two people who run a household together share one assistant: bills and renewals, repairs and the people who do them, the calendar of the house and of each of them, school and travel. Each also keeps things the other does not see. This case adds what the first did not have: more than one person.

What it does, by example:

- A renewal notice arrives. A role makes it a piece of work for both, finds two quotes, and asks whichever of the two answers first; the other sees the answer in the thread.
- A repair needs someone home on Tuesday. A role asks both, books the slot the first one free gives, and tells the other.
- One of them asks the assistant to plan a birthday for the other. That thread, its work and what the roles remember of it are hidden from the other person.
- A payment above a set amount needs both to approve; below it either one may.

What it adds to the four parts:

| Part | What the shared case adds |
|---|---|
| Kinds of work | The same kinds, each with its people: both, or one of them. A piece of work for one is private to that one |
| Connectors | Each person's own mail and calendar, plus the household's shared ones. A connector knows whose account it reads |
| Roles | The same roles, serving two people. A role answers to whichever person it acts for, and never quotes one person's private thread to the other |
| Permission rules | Per person and per action: what needs one person's yes, what needs both, and who may grant a standing "may" |

## 7. The gaps

What the Work OS needs that the coordination layer does not give today. Each names where yard has it tangled with the factory, or does not have it.

| # | Gap | Where yard stands | Where it belongs |
|---|---|---|---|
| 1 | A place for an app to bring events in as posts, with a key so one outside thing (a mail thread, a meeting) maps to one board thread | Only GitHub, built into `yardd`. Streams with keyed threads (console-api.md, "Streams") are the nearest part | Coordination |
| 2 | Pieces of work of kinds the app names, with the app's states and check, and threads linked to them | "Piece of work" exists (`works` table) with no states; tickets carry states but are the factory's. A post's `ticket` field names one kind | Coordination |
| 3 | Permission rules per kind of action and per recipient, with a standing "may" the owner can turn on for one thread | Rules are per command and per role. Cards ask, but no rule says when a role must ask | Fiber holds the rule: it already stops a tool call before it runs, asks, takes the reply and keeps a grant for the session. It lacks two things: grants scoped by a tool's arguments, such as a recipient, and grants that outlive one session. The second is coordination's: it stores each standing grant ("may reply" in one thread), lets the owner take it back, and passes the grants in force to Fiber as rules when it starts a session. Coordination also turns Fiber's ask into a card and the owner's answer into Fiber's reply |
| 4 | A role wakes on a date stored in a piece of work ("30 days before its due date"), and the wake moves when the date does | A role's commitment wakes it at a time (`at:`, `in:`) or every few hours or days (`every:`) (roles.md, section 2). Nothing ties a wake to a date held in a piece of work, so a changed due date leaves the old wake | Coordination |
| 5 | More than one deployment on one machine | One state directory and one socket per config; untested twice on one host. Eval E5 runs a second `yardd`, the nearest test | Fiber's side is met: each deployment sets its own Fiber home. A Unix socket path on macOS is limited to 103 bytes, so each home's path is kept short. Coordination's side is open |
| 6 | A card whose answer is an edited text ("Send, with my edits") | Cards carry choices and free text; an edit of a draft that then goes out is not a card kind | A Fiber gap too: its reply to an ask carries a decision, feedback and whether to remember it, and no edited arguments. Fiber needs a reply that carries them, so its log holds what was sent. Coordination adds the card kind |
| 7 | Memory of people: who someone is, what they asked before, what was promised them | The journal holds a role's commitments; nothing is keyed by a person outside the team | Partly met: Fiber gives each deployment its own memory store. Keying it by person is coordination's: a person is a record any app may name, as a piece of work is, and each app adds its own notes to it |
| 8 | More than one person: two people each with an identity, a passkey, their own lists and notifications, and a card that one, either or both must answer | One owner. identities.md has one owner identity; the console and the app are that owner's; a card is answered by the owner | Coordination |
| 9 | Privacy between people: a thread, a piece of work and a role's memory of it seen by one person only, and nothing read there reaching anyone who may not see it | Every thread is the owner's to read; nothing hides a thread from a person, since there is only one | Coordination. Each session is bound to one audience, the set of people who may see its subject. It reads only threads and memory whose audience includes its own, and posts only where the audience is the same; a session on a private thread cannot post in a shared one. The same holds for acts outside the board: a mail, a message, a calendar change or a document comment whose recipients or readers include a person outside the session's audience is a crossing. The connector reports who will see each act, and Fiber's permission check asks before a crossing, as for a send. What must cross, such as "keep Saturday free", goes as a draft card the private thread's person approves, and the shared thread gets only the approved text. Fiber's part: a session's memory store is per audience, not per deployment |
| 10 | Acting for whom: a send or an approval made on one person's behalf, with that person's account and recorded as theirs | Every outward act is the factory's own (its GitHub App); the owner's answers are recorded as the owner's | Coordination records it; the connector picks the account |

Gaps 1, 2 and 4 are the coordination layer's line with apps. Gap 3 is mostly Fiber's, and needs one addition there: grants scoped by arguments. Gaps 5 to 7 are smaller and could be built for the factory first, since the factory gains from each. Gaps 8 to 10 come from the shared case. They are the largest change: yard has assumed one person from its first design, in its identities, its console and every card.

## 8. What this says about the line

The four parts of section 3 were enough to describe the one-person Work OS. Nothing in it needed a change to how threads, roles, decisions or sessions work, and cards gain one kind, the edited draft (gap 6). The shared case does need changes there: a thread and a session seen by one person only, and a card that one, either or both people must answer (gaps 8 and 9). What it needed was hooks: for events in (gap 1), for the app's own kinds of work (gap 2), and for the app's own permission rules (gap 3, held in Fiber). The line between coordination and the factory is in the right place. The work is to make those hooks, to widen threads, cards and sessions from one person to several, then to write the factory itself in the four parts, which proves the line by moving the ticket pipeline from coordination's core into an app.

Rejected: treating the Work OS as a second factory with different ticket kinds. A request is not a ticket with a different label: it has no build step, its check is outside any repo, and its actions go to people.

## Tickets

None from this document. Coordination is proven in yard first and built again in Fiber later, to Fiber's standards, once it has shown what it must be. Each row below is one design document with its tickets; a row that covers several gaps does so because they change the same parts and are built together.

| Order | Design document | Gaps | Where |
|---|---|---|---|
| 1 | More than one person: identities, private threads and sessions, cards for one, either or both, acting on whose behalf | 8, 9, 10 | yard |
| 2 | Pieces of work of an app's kinds, with states, checks and date wakes | 2, 4 | yard |
| 3 | Events in: an app's connectors post to keyed threads | 1 | yard |
| 4 | People as records, with each app's notes | 7 | yard |
| 5 | Fiber's asks as cards: an ask becomes a card, the answer becomes Fiber's reply, standing grants stored, revoked and passed to each new session, and a card that sends an edited draft | 3 (the bridge and standing grants), 6 (the card) | yard |
| 6 | Two deployments on one host: state directory, socket and port per config, tested | 5 (coordination's half) | yard |
| - | Grants scoped by a tool's arguments; a reply to an ask with edited arguments | 3, 6 (the reply) | Fiber tickets, not designs here |

The shared assistant of section 6a is the second app that proves the layer, so the document it alone needs comes first.
