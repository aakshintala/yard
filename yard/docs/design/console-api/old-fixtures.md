## Old topic fixtures

`console/check.sh` still checks `fixtures/topics/*.json` and `fixtures/topics.json` against the two tables below, and its self-test edits those files.
They are the contract before threads replaced topics.
The page reads the thread fixtures of Read endpoints.
This section goes when the code and the self-test move to the thread fixtures.

### GET /api/topics/{id}, as the old topic fixtures hold it

One topic: its root, every post after it, and who owes the next.
Fixture: `fixtures/topics/*.json`.
`{id}` may be any post in the topic, as with `yard read --topic`; the reply names the root.
A post in no topic: 404.
Any topic is readable, the owner a member or not.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `id`, `kind`, `at`, `last_at`, `from`, `to`, `ticket`, `label`, `keep_list`, `title`, `state`, `owes`, `closed_at`, `closed_by` | | As in a topic summary | As in a topic summary |
| `resolution` | string or null | The text of the event that settled the thread without an answer: "Withdrawn: t-<n> closed: <reason>", "Withdrawn by <role>: <why>", "Dismissed by the owner", "Closed by the owner with a note", or an alert's clearing line; null while it is open or when an answer settled it | the settling card-resolved event |
| `question` | object or null | The structured body of a question's root; `null` for a note | the root's body |
| `question.context` | string[] | Facts the owner needs | question body |
| `question.options[].key` | string | `A`, `B`, … | question body |
| `question.options[].label` | string | The option in a few words | question body |
| `question.options[].recommended` | bool | The asking role recommends it | question body |
| `question.options[].for` | string[] | Arguments for | question body |
| `question.options[].against` | string[] | Arguments against | question body |
| `question.recommendation` | string | The recommendation and why | question body |
| `posts[].id` | integer | Post id | posts.id |
| `posts[].at` | ms | When | posts.at |
| `posts[].sender` | string | Who wrote it | posts.sender |
| `posts[].kind` | `question`, `note`, `reply`, `answer`, `closed` | Kind | posts.kind |
| `posts[].text` | string | The post. For a question's root, its title; for a `closed` post, the closing text, which may be empty | posts.body |

`posts` is the root and then every post in the topic, oldest first.
The question body's `topic`, `keep_list` and `title` are the summary's `label`, `keep_list` and `title`.

### GET /api/topics, as the old topic fixtures hold it

Lists of topic summaries for the Roles and Tickets tabs and the archive.
Fixture: `fixtures/topics.json` (every topic; in fixtures mode the app applies the query itself).
So that it can page by the closing post's id, as `yardd` does, each fixture summary also has a `closed_post`: that id for a closed topic, `null` for an open one.
The API does not return it.

Query: `state=open|closed` (default `open`), `role=<name>` (topics between the owner and that role), `ticket=t-<n>` (topics about that ticket), `before=<id>` (closed only: the next page).
Filters combine.
An unknown role or ticket gives an empty list, not 404.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `topics[].id`, `topics[].kind`, `topics[].at`, `topics[].last_at`, `topics[].from`, `topics[].to`, `topics[].ticket`, `topics[].label`, `topics[].keep_list`, `topics[].title`, `topics[].state`, `topics[].owes`, `topics[].replies`, `topics[].last`, `topics[].closed_at`, `topics[].closed_by` | | A topic summary, as in needs-you | As in needs-you |
| `next_before` | integer or null | Pass as `before` for the next page of closed topics; `null` on the last page and for open lists | the id of the post that closed the page's last topic |

Each summary has the fields of the thread list below, with `owes` a string array.
Open topics come oldest first by `last_at`, unpaged: the owner has few open at a time.
Closed topics are the archive: newest first by the post that closed them, 20 to a page; `before=<id>` returns those closed by a post with a smaller id.

By default the console lists only topics the owner takes part in: the owner wrote the root, is its addressee, or wrote in a topic for `all`.
Topics between roles are listed only under `all=1` (and a channel's under `work=<slug>`); the roles' own posts reach the console through activity.

## Old amendment numbers

Each old amendment now lives in the sections named here.

| Old amendment | Now in |
|---|---|
| Amendment 2026-12-03 | Read endpoints (`GET /api/activity`, `GET /api/tickets/{id}` review and decisions); What `yardd` posts (CI alerts); Tickets, The ticket page |
| Amendment 2026-12-03 (2) | Console API; Words on the page; Read endpoints (`GET /api/nav`, `GET /api/topics`, `GET /api/topics/{id}`, `GET /api/direct/{role}`); Write endpoints; The board (Threads and posts, Kinds, Headlines, Tags, Who gets a post, Channels, Alerts to the owner, The owner as a participant); Screens |
| Amendment 2026-12-05 (channels) | Words on the page; The board (Needs you, Unread, Channels, Direct); Layout and keys |
| Amendment 2026-12-05 (2) | The board (Whether the role has it, Whether anything is being done); Read endpoints; Screens, The thread |
| Amendment 2026-12-05 (3) | Superseded: threads never close (The board, Threads and posts) |
| Amendment 2026-12-05 (4) | The board, Rename; Write endpoints; Screens, The phone |
| Amendment 2026-12-05 (5) | Read endpoints (`GET /api/nav`, `GET /api/topics`, `GET /api/direct/{role}`); The board, Unread; Pictures and marks; Screens |
| Amendment 2026-12-05 (6) | Pictures and marks |
| Amendment 2026-12-05 (7) | Screens, The thread |
| Amendment 2026-12-05 (8) | Screens, Other cards |
| Amendment 2026-12-05 (9) | Notifications |
| Amendment 2026-12-06 (10) | The board, Channels (Hide); Read endpoints (`GET /api/nav`); Write endpoints; Screens, The thread beside its channel |
| Amendment 2026-12-06 (11) | Search |
| Amendment 2026-12-06 (12) | Files on a post |
| Amendment 2026-12-06 (13) | System; Settings; Tickets, The ticket page |
| Amendment 2026-12-06 (14) | What `yardd` posts; Read endpoints (`posts[].detail`, `posts[].card`) |
| Amendment 2026-12-07 (15) | What `yardd` posts, Alerts a role acts on |
| Amendment 2026-12-07 (16) | Screens (The thread's bar, The thread, A post's actions); Read endpoints (`GET /api/topics`, `between=roles`) |
| Amendment 2026-12-07 (17) | Screens (The box, Where a new thread goes, A send that got no answer, Quoting a part of a post) |
| Amendment 2026-12-07 (18) | Screens, The thread |
| Amendment 2026-12-07 (19) | Screens, The thread's bar |
| Amendment 2026-12-07 (20) | Screens (The thread beside its channel, The thread's rail, The question card, A post's actions, Spacing); Read endpoints (`question.options[].body`, `refs[]`) |
| Amendment 2026-12-08 (21) | Screens, The phone |
| Amendment 2026-12-08 (22) | Words on the page; The board, Channels; Tickets; Screens (Reactions, A post's actions, The box); System; Reports |
| Amendment 2026-12-09 (23) | Screens (Inbox, One set of status marks, The Mac's shell, The phone); Read endpoints (`GET /api/inbox`); Tickets; Reports; System |
| Amendment 2026-12-09 (24) | The board, Direct; Screens, The Direct box |
| Amendment 2026-12-09 (25) | Tickets, Milestones |
| Amendment 2026-12-10 (26) | Sessions |
| Amendment 2026-12-13 (27) | What `yardd` posts, A stop's notice |
| Amendment 2026-12-13 (28) | The board; Read endpoints; Write endpoints; What `yardd` posts; Tickets |
