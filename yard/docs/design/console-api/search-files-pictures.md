## Search

One row per thread, with its best matching line and a count of matches: a thread has a title the owner knows it by, and one busy thread would otherwise fill the list.
Three chips narrow it.
Threads, tickets and sessions are searched, each a kind, and the client also finds channels and roles by name ("Channels and roles" below).
Events are not a kind: they are many and are read by a role's query, not by eye.

### What is searched and how

| Item | Rule |
|---|---|
| Threads | A thread's title, the text of each post in it that is not an `event`, and the names of its posts' files (not their contents). Every thread, those in hidden channels included, the owner subscribed or not. The hidden first post of a role's Direct conversation is not searched, as a post or as a title, like a stand-up's: only a title a rename stored finds the conversation itself (t-1947). Its messages and the threads in it are searched like any other |
| Tickets | A ticket's id, title and body, open or closed |
| Sessions | The events of every run the reader may read ("Sessions" below) |
| Words | Every word of the query must be in the thread or the ticket; the last word matches the start of a word, so results follow typing. Case and accents are ignored. Punctuation separates words; nothing in the query is an operator |
| Bounds | A query is 2 to 200 bytes after trimming. A shorter one returns nothing and is not an error; a longer one is 400 |
| Order | Results whose title holds every word come first, then the rest; each group by latest activity, newest first. 20 to a page |
| The index | A full-text index in the store, written in the same transaction as the post, the title or the ticket it covers, and built from the existing rows when the store is upgraded |

### On screen

| Item | Rule |
|---|---|
| Where | Under 900px, Search in the bottom bar opens search over the whole screen with the box in focus; the field is a capsule, the shape of the other floating controls. From 900px, the search capsule in the left column and the shortcut Command-K (Control-K off the Mac) open a panel 640px wide at the top of the window |
| Chips | Under the box. Kind: All, Conversations, Tickets, Sessions, Channels and roles. In: a channel, General or a role's page. From: a role or the owner. In and From describe posts, so with either set only conversations show. Opened from inside a channel or a role's page, In starts set to it; one press clears a chip. In and From do not apply to a session hit: with Sessions the only kind chosen they are not drawn, and with all kinds they narrow threads and tickets only. With Channels and roles chosen they are not drawn and are ignored, and another Kind brings back what they were set to |
| Channels and roles | A group under that heading, above the other results. It holds each channel, General and hidden ones included, and each role that has a word of its name starting with each word of the query, ignoring case and accents, and every other mark written over or under a letter, such as Arabic's vowel marks; a channel also matches by its slug, a role by its id. A channel's purpose is not searched. A channel or role whose shown name equals the query comes first, not one whose slug or id does, then the rest by latest activity. A row is the name, after the channel's sign or the role's mark, with "Hidden" where that holds. The client matches against the channels and roles it already holds from Home's read, so the group shows as the owner types, waits for no search and needs no route; until that read is in, it is absent. The 2-byte minimum holds. At most five show, then "Show all <n>". It shows with Kind on All and nothing chosen in In or From: an In set by the page search was opened from does not hide it until the owner makes a choice in In or From, and with both on Any it shows again. With Kind on Channels and roles it shows alone, every match, and no search is sent. With another Kind it does not show. A search that fails leaves it above the error |
| A thread's row | The title; its place, with "Hidden" where that holds; the best matching line as "<Sender>: <text>", cut to 140 bytes around the first match; "<n> matches" above one; the time of its latest post. Matching words are bold |
| A ticket's row | Its id and title, its state, and the matching line of the body when the title does not hold the words |
| A session's row | The ticket's id and title, or the role's name for a run with no ticket; the event's kind; when; and the snippet, with the found words bold. It opens the run's page at event `n`, scrolled to it and marked |
| Opening | A thread opens at its first matching post (beside the channel from 900px), with the words marked and a control that steps to the next and the previous match and reads "2 of 4". A ticket opens its page. A channel opens, and stays hidden if it was; a role opens the conversation with it, empty when there is none yet |
| Keys | From 900px, Down from the box to the rows, Up and Down through them, the channels and roles first, Return opens, Escape closes the panel and returns focus to where it was |
| While typing | The page asks 200 ms after the last key and drops an answer to an older query; under 2 bytes it asks nothing |
| Nothing found | "Nothing matches", and which chips are set, only when no channel or role shows either |

### The reads

| Read | Rule |
|---|---|
| `GET /api/search?q=<words>&kind=<topic or ticket>&in=<work slug, "general" or "role:<name>">&from=<role or "owner">&before=<cursor>` | Returns `{"results": [...], "next_before": <cursor or null>}`. 400 `kind`, `in`, `from` or `before` for a value it does not know, and `q` past 200 bytes; the error names the parameter. With `from`, only that sender's posts are searched, not the title; with `in` or `from`, no tickets. A thread's `matches` counts its posts that hold a word of the query, and `line` is its post holding the most words, newest first on a tie, or the root when only the title matched. Its `activity` and `role_machines` are as in the thread list |
| A `topic` result | `{"kind": "topic", "id", "title", "place": {"kind": "work", "general", "role" or "direct", "name", "slug", "hidden"}, "matches": <count>, "line": {"post", "sender", "text", "at"}, "last_at", "in_title": <bool>}`. `direct` is a role's Direct conversation itself: its place is `{"kind": "direct", "name": "Direct", "slug": null, "hidden": false}` and its `title` the role's id, which the app shows as the display name when there is one, with "Direct" under it; `line` holds the renamed title that matched. A message or a thread inside the conversation keeps the kind `role` |
| A `ticket` result | `{"kind": "ticket", "id", "title", "state", "line": <text or null>, "last_at", "in_title"}` |
| `GET /api/topics/{id}?q=<words>` | Adds `"matches": [<post id>, ...]`, oldest first |
| `GET /api/sessions/search` | "Sessions" below |

Search is a read like the others: it needs what they need and no more.

## Files on a post

A role that makes a chart, a mock or a page of its own hands it to the owner as a file on a post, and the owner shows a role a screenshot the same way.
A page of HTML opens in the browser, sealed from the console by a header on the response, never inside the console's own page, where its script would act as the owner.

| Item | Rule |
|---|---|
| Who attaches | A role: `yard post ... --file <path>`, repeated. The owner: a control in the reply box and the new-thread box, which takes a file, a photo or a pasted image |
| How many, how large | At most 10 files on a post and `[console] file_max_bytes` each (default 10 MB). A post over either is refused whole, with the reason, and nothing is stored. `files/` holds at most `[console] files_max_total_bytes` (default 5 GB), and an upload is also refused when it would leave the disk under the floor the disk check uses. System and `yard settings` show the total in use |
| What is accepted | The kinds in `[console] file_kinds`. Default: PNG, JPEG, WebP, GIF and PDF, each told by its leading bytes whatever its name; and the text kinds HTML, SVG, Markdown, CSV, JSON and plain text. A text kind must be valid UTF-8 with no NUL byte, and which one it is comes from the end of its name (`.html`, `.htm`, `.svg`, `.md`, `.csv`, `.json`); any other name is plain text. A name never makes a file an image or a PDF, and bytes that are an image are an image under any name. Bytes that start with an image signature but whose header gives no width and height are kept as the kind `other`, which `file_kinds` does not list and which is always taken: it is served as a download, never as an image. The name is kept for show, at most 120 bytes, with any path removed |
| Stored | The bytes as sent, as a file in `files/` beside the database, named by its content hash, and a row holding the post, the name, the kind, the size and the hash. The same bytes attached twice are stored once. A file is never run or unpacked by `yardd`. A copy of the store is the database and `files/` together. The backup keeps one `files/` in `backup_dir` beside its copies of the database, brought level after each copy: a hash it lacks is copied in, and one gone from the live `files/` is removed. There is no move command: a move by hand copies the database and `files/` both, and `yard doctor` shows what a move left behind |
| An image | Drawn in the post under its text, at most 360px tall and the post's width, loaded when it nears the screen, its space reserved from `width` and `height`. A press opens it at full size. Several images sit in a row that wraps. App only: a thread's entry in a channel's list draws each image as a 72 point square with 8 point corners, cropped to fill, in a row that wraps 8 points apart; a press opens it at full size, and one that is loading, failed (the Retry icon, pressed to read again), removed or missing keeps its place in the row (app.md, Files on a post in the app; t-1753). An open thread and a role's Direct page keep the size above |
| Any other file | A row under the text: a sign for its kind, its name and its size. A press opens the viewer in a new tab; for a PDF the viewer starts the download. The app differs for the four text kinds it draws itself (Opened from the app) |
| Served | `GET /api/files/{id}` to any reader but a job's token (Passkey, Every read wants a reader), with the stored kind and never one taken from the upload, `X-Content-Type-Options: nosniff`, `Cache-Control: private, immutable` and a `Content-Disposition` that names the file. An image is `inline`. A PDF is an `attachment`. A text kind is served only into the viewer's frame, which the request shows by `Sec-Fetch-Dest: iframe` and `Sec-Fetch-Site: same-origin`; any other request for it is answered 303 to the viewer. It carries `Content-Security-Policy: sandbox allow-scripts; default-src 'none'; script-src 'unsafe-inline' <hosts>; style-src 'unsafe-inline' <hosts>; img-src data:; font-src data: <hosts>; report-uri /api/files/blocked`, where `<hosts>` is each host of `[console] file_script_hosts` as `https://<host>`. The media type is `text/html` for HTML, `image/svg+xml` for SVG and `text/plain; charset=utf-8` for every other text kind; SVG is a text kind, served only into the viewer's frame, since it can hold script. An image or a PDF carries `Content-Security-Policy: default-src 'none'; sandbox`. `other` is `application/octet-stream`, an `attachment`, under the same policy. An HTML file with live figures is served under a stricter policy (With live figures) |
| Read as text | `GET /api/files/{id}/text` returns `{"id", "name", "kind", "text"}` as `application/json` with `X-Content-Type-Options: nosniff`, for the kinds `markdown`, `text`, `csv` and `json`, so a client can draw the file itself. It takes the same readers as `GET /api/files/{id}`, and never sends the file under a type a browser would run. Any other kind is 404 `kind`; a removed or missing file is answered as `GET /api/files/{id}` answers it. It changes nothing in how that read or the viewer serves a file |
| The viewer | `GET /files/{id}`, to a signed-in session: a page from `yardd` that holds the file's name and, for a text kind, one frame, `sandbox="allow-scripts"`, showing the file. The viewer's own policy is `default-src 'none'; style-src 'unsafe-inline'; frame-src 'self'`, so the frame can be sent to no other address. The guarantee that a file reaches nothing rests on three rules yard sets, and a browser that changes how it reads one of them is checked against that rule: the viewer's header `frame-src 'self'`, the only rule that keeps the frame from navigating itself, by a link or its own address, to another host (a sandboxed frame may navigate itself, and `navigate-to` never shipped); the file's own header policy, `default-src 'none'` with only the listed hosts, which stops its loads, fetches and connections; and the frame's sandbox, `allow-scripts` alone, with no `allow-top-navigation*`, `allow-popups*`, `allow-forms` or `allow-same-origin`, which stops the top window's address, new windows and forms. The browser test runs in full Chrome and in chrome-headless-shell, and CI fails it if either is missing. For a PDF it holds the name and starts the download. Without a session it shows the passkey sign-in and then does the same |
| With live figures | An HTML file that names queries (`design/pages.md`, HTML with live figures) may be handed figures, so it loads nothing from any host, listed or not. Any HTML file whose bytes hold `yard-queries`, in either case and anywhere, is one, whether or not its declaration can be read, and only such a file is ever handed figures. It is served with `Content-Security-Policy: sandbox allow-scripts; default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:; font-src data:; base-uri 'none'; form-action 'none'`, `Connection-Allowlist: ()` and `Cache-Control: no-store`; its blocked loads are not reported, since no host could be listed for it. Its viewer's policy is `default-src 'none'; script-src 'self'; connect-src 'self'; style-src 'unsafe-inline'; frame-src <host>/live_probe <host>/api/files/{id}`, so the frame holds that one file, or the empty probe, and no other file here, whose policy may list hosts. The viewer runs one script of `yardd`'s, `/live_file.js`: it reads `GET /api/files/{id}/figures` with the reader's session, posts the results into the frame, and shows whose figures they are, their time and every failure above the frame, where the file cannot draw. It acts on no message from the frame, and hands nothing more in once the frame has loaded a second time. Every other HTML file, and its viewer, is served as the rows above say |
| The seal is shown first | Before the viewer loads a file with live figures, it opens `GET /live_probe`, a page of `yardd`'s that holds nothing and needs no session, in a frame with the same sandbox and the same `Connection-Allowlist: ()`, under a content policy that lets it ask this console. The probe tries a request, a prefetch and a WebRTC call. Figures are read and handed in only when none got out, while the same request and a call from the viewer itself worked. When one got out, or the probe gave no answer in 10 seconds, the file is shown with no figures, its queries are not run for this reader, and the line above the frame says why. The probe is gone before the file loads, so the file can neither slow it nor answer for it |
| What the seal does | The file runs in the frame with an origin of its own. Its script runs. It cannot read the console's cookies or storage, cannot read an answer from the console, and a write it sends carries no console `Origin` and is refused by the rule every write already follows. It cannot fetch or post, open a window, submit a form, or move its frame or the tab to another address. It may load scripts, styles and fonts from the listed hosts and nothing else. A page a role writes therefore holds its own data, and shows what was true when it was made |
| What the seal does not do | A request to a listed host has an address the page chooses, so a page can put what it shows into that address and the listed host receives it. Nothing reaches a host that is not listed. Each host added to the list is one more place a page can send to; an empty list closes this. It does not arise for a file with live figures, which loads from no host. For such a file, `Connection-Allowlist` is what stops WebRTC, prerendering and early connections, which a content policy does not stop: without it, Chrome 158 sent WebRTC packets, and a prerender request with its whole address, from a frame under this policy. A browser that does not follow the header is given no figures (The seal is shown first), so the file shows without them there: expect that of Safari and Firefox, which had announced no support for it in June 2026 (UNVERIFIED in either). Not probed: prerendering, which a page cannot see leave. The browser test shows it closed in the Chrome it runs in; UNVERIFIED for older versions that follow the header, 152 to 157 |
| The listed hosts | `[console] file_script_hosts`, a kept setting: a list of bare host names, matched exactly, `https` only. A bare host name is ASCII with two labels or more, each 1 to 63 characters of `a-z`, `0-9` and `-`, not starting or ending with `-`, at most 253 characters, with a last label that is not all digits; uppercase, a trailing dot, a single label, an IP address, non-ASCII, an empty entry, white space, a wildcard, a port, a scheme or a path stops `yardd` at start, with the reason. It ships holding one public library host, `cdnjs.cloudflare.com`; an empty list lets a page load nothing. When a page is stopped from loading something, the browser tells `yardd`, which writes the event `file.blocked` with the host and the file, so the list is grown from what pages were found to need |
| Opened from the app | The app draws a `markdown`, `text`, `csv` or `json` file of at most 1 MB (1,000,000 bytes) on a screen of its own, from Read as text, with "Open in browser" on it (app.md, Files on a post in the app). For a larger one, and for HTML, SVG and PDF, it opens the viewer's address, `<origin>/files/<id>`, in the system's browser. No address carries a permission |
| A role reads one | `yard read` lists a post's files as `{id, name, kind, size}`; `yard file get <id> --out <path>` writes the bytes. A role may get a file of any post it may read |
| How a role's file travels | On the socket a role already uses, in chunks: `file begin` with the name and size, `file chunk` with at most 512 KiB each, in order, and `file end` with the hash, which `yardd` checks. `yard file get` reads by id, offset and length (`file read`). An upload not ended within an hour is dropped: `yardd` sweeps each tick, and a read of one past its hour is refused before the sweep. `file begin` and each `file chunk` check the total and the disk floor, counting what open uploads declared and have not yet written, so an upload never ended cannot fill the disk. Each `file chunk` is one write transaction from the upload's lookup to the append, so two chunks at one offset cannot both be taken. `yard post --file` uploads every file first and posts only when all were taken; on a refusal it prints the reason and posts nothing |
| Removing | The owner may remove a file from any post, and a role from its own: the row stays with `removed: true`, the file is not served, and the post reads "<name> was removed" in its place. The bytes stay on disk |
| Deleting bytes | Only `yard file purge`, run by the owner: it lists the hashes that no row uses, counting neither a removed row nor a dropped one but counting an upload still waiting for its post, each with its own size in the text and in the JSON (`hashes: [{hash, bytes}]`), and deletes them on `--yes`. Nothing deletes bytes on a timer |
| A missing file | When a row's bytes are not on disk, as after a restore of the database alone, the read marks the file `missing`, the post shows "<name> is missing", and `GET /api/files/{id}` is 404. `yard doctor` lists missing hashes and hashes no row uses |
| Search, notifications | A file's name is searched with its post's text; its contents are not. A notification does not mention files |
| Changing | The size and the kinds are operating settings; none of the three needs a release |

Files are stored outside the database because they are larger and many, and would be copied with every backup of the store.

### A reply of files alone, and the draft's files

- In a reply, files alone enable Send: a screenshot needs no words.
  `yardd` takes a reply, or an answer, with blank text when it carries a file, and still refuses one with neither.
  A new thread still needs text, because its first line is its headline.
- A kept draft keeps its uploaded files with its text, in `yard.files.<box>` beside `yard.draft.<box>`, as `{id, name, kind, size}`.
  Leaving the thread, a reload, a refused send and an uncertain send lose nothing; only a send `yardd` accepted clears the files it carried, and emptying the text does not clear them.
  An upload under way or refused is the page's alone and is not kept.
- `yardd` drops an upload not put on a post within an hour, so the page asks `HEAD /api/files/{id}` for each kept file once a page load, and again after a send refused with `files`: a 404 shows that file as gone, with its remove control, and Send stays enabled and carries the rest.
- The read-back after an uncertain send compares the text and the set of file ids: a post that matches both counts as sent.
  A send's files are never put on a post apart from the post, so a refused file leaves the question open and the thread unwritten.
- Files picked together are all listed as uploading when picked, so Send waits for each.

### Contract

| Where | Rule |
|---|---|
| Writes | `POST /api/files`, a session write with the bytes as the body and the name, percent-encoded UTF-8, in `X-Yard-File-Name`: returns `{"id", "name", "kind", "size"}`. `?unnamed=1` says the sender gave the file no name and the one in the header is the client's, as for a pasted image; an empty name says the same. The notification's text reads it (app.md, Encrypted notifications). 400 `kind`, 413 `size`. The row of a file not put on a post within an hour is dropped; its bytes wait for a purge |
| Writes | `POST /api/topics`, the reply write and the answer write take `"files": [<id>, ...]`: 400 `files` for more than 10, an unknown id, or one already on a post |
| Writes | `DELETE /api/files/{id}`. `POST /api/files/blocked` takes the browser's report. It needs no session and is outside the `Origin` rule, because the frame that sends it has no origin; it accepts only a report whose blocked address and whose file id parse, of at most 4 KB, stores the host and the file and nothing else from it, and writes at most one event a minute for a file |
| Reads | `posts[].files`: a list of `{"id", "name", "kind", "size", "width", "height", "removed", "missing"}`, with `width` and `height` only on an image, in `GET /api/topics/{id}` and `GET /api/direct/{role}` |
| Reads | `GET /api/files/{id}`; `HEAD /api/files/{id}`; `GET /api/files/{id}/text`; `GET /api/files/{id}/figures`, `{file, role, role_configured, filling, refresh_secs, failure, failures, results}`, where `results` is null or `{filled_at, queries: {<name>: {columns, rows, figures_at, error?}}}`, `failure` says why the last read as a whole failed and `failures` is always empty (404 for a file that names no queries, and with pages off); `GET /files/{id}`, the viewer |
| `yard post` | `--file <path>`, repeated; the client uploads each in chunks first |
| `yard file` | `get <id> --out <path>`, `rm <id>`, `purge [--yes]` by the owner; on the socket `file begin`, `file chunk`, `file end` and `file read` |
| `yard doctor` | Lists missing and unused hashes in `files/` |
| Config | `[console] file_max_bytes`, `[console] files_max_total_bytes`, `[console] file_kinds`; `[console] file_script_hosts`, a kept setting |
| Events | `file.added`, `file.removed` (post, name, kind, size); `file.blocked` (file, host) |

## Pictures and marks

### Role marks

A role has a mark: one glyph from a set the console ships and one colour from the console's palette.
The mark is what shows for whoever has set no picture, and while a picture loads.

- A role picks its own with `yard role mark --glyph <name> --colour <name>`; `yard role mark --list` prints both sets.
  Admin may set any role's.
  It is an operating setting in the sense of settings.md, stored in the database and changed without a release, but it is not a `yard set` key.
  With one flag, the other part stays as it is.
- No two roles hold the same pair.
  A pair another role holds, picked or derived, is refused with the holder's name; an unknown name is refused.
- A role that has picked none gets one derived from its name, so every role always has a mark, and reads the same derived mark every time.
  The derived glyph is a fixed function of the role's name; of two unpicked roles that get the same glyph and colour, the later name takes the next free one.
  The derived colour is, of the eight colours, the free one farthest in hue from the colours other roles already hold, the earliest in the set on a tie, with the roles taken in order of name.
- The set starts at 24 glyphs and 8 colours, each colour in a light and a dark value.
  One file under `yard/console/` holds them; `yardd` validates against it.
  No colour is yellow.
  A name that has shipped is never renamed or removed.
- The owner's mark is the glyph `owner` and `yardd`'s is `yard`, both in the text colour and outside the set.
- A change writes `role.mark_changed`.

### Pictures

Each role and the owner may set a picture.

| Item | Rule |
|---|---|
| Who has one | Each role and the owner. The store keys a picture by the name that posts carry, so a second person or a person's own agents need no other table later |
| Setting | A role: `yard role picture <file>`, and `--clear`. A role may also set a close-up of its picture, drawn at small sizes: `yard role picture --small <file>`, checked as the picture is, and refused while it has no picture; `--small --clear` clears only the close-up (with none, it says so and writes nothing), `--clear` clears both, and a new picture clears the close-up, which showed the old one, and says so. The owner's picture has no close-up. The owner: Settings, "Your picture", which takes a file or the camera roll; `POST /api/picture` with the bytes as the body, `DELETE /api/picture`. Each sets only its own |
| What is accepted | PNG, JPEG or WebP by its leading bytes, not by its name or a header; at most 512 KB; between 64 and 1024 pixels a side, read from the file's header. Anything else is refused with the reason (400 `type`, `size` or `dimensions`; `size` for a file over the limit), and nothing is stored. A body over the picture route's body cap (1 MiB) gets the same 400 `size` refusal with the same reason, from its declared length and without keeping the rest of the body, not the generic 413 other routes give. SVG is refused: it is a document that can carry script, and the console would have to trust it |
| Stored | The bytes as sent, in the database, with their type, size, a content hash and when they were set. One per name; setting replaces. A close-up is kept the same way, one per name, in its own table (`small_pictures`; P-17806). The server does not resize or re-encode |
| Served | `GET /api/pictures/{name}?v=<hash>`, and `?small=1&v=<hash>` for the close-up, to any reader but a job's token (Passkey, Every read wants a reader), with the stored type, `X-Content-Type-Options: nosniff`, `Content-Disposition: inline` and a year's `Cache-Control: private, immutable`. Without a picture, or without a close-up where one is asked for: 404 |
| Drawn | In a circle, cropped to cover from the centre, wherever a mark is drawn. The app draws a role's close-up there in place of the picture when it has one, and the full-size viewer shows the picture. The console draws the mark when the read gives no picture or the image fails to load. A retired role (nav's `retired`) keeps its picture, drawn without colour, and without one its mark is grayed, wherever the app draws that role's picture or mark, in light and dark. The one exception is the full-size viewer, which shows the stored picture as it is (D-1579-1) |
| Changing | An operating setting, no release. A change writes an event `picture.set` or `picture.cleared`, with `"small": true` in its subject for a close-up, and one for each thing changed; it posts nothing and starts no role |
| In nav | `roles.<name>.picture`: the content hash, or `null`; `retired.<name>.picture` and `owner.picture` the same. `roles.<name>.small` and `retired.<name>.small`: the close-up's hash, or `null` |

A picture is never fetched by URL: the console would fetch from wherever a role names, and the owner's address would go with it.

### Display names

A role may set the name the owner sees in place of its id.
The id (roles.d) stays what addresses it.

| Item | Rule |
|---|---|
| Setting | A role: `yard role name <text>`, and `yard role name --clear`. Only its own, checked against its token as `yard role picture` is |
| What is accepted | 1 to 24 characters: ASCII letters, digits, spaces and hyphens, with no space at either end. Compared without case, a name equal to another role's id or display name, or to `owner`, `admin`, `yard`, `yardd`, `you` or `all`, is refused with the reason. A role's own id is its to take. No two roles hold one name: a removed role keeps its name for when it is added again, but another role may take it, and then the removed role has none. A role added under an id that another role shows as its name has the id: `yardd` clears that name at the reload or start that brings the role in |
| Changing | An operating setting, no release. A change writes the audit action `role.name_set` or `role.name_cleared` (its actor `yardd` when `yardd` cleared it); it posts nothing and starts no role |
| In nav | `roles.<id>.name`, or `retired.<id>.name` for a retired role: the display name, or `null` |
| Label | A role's label is its display name, else its id. A name starts a sentence as written; an id is capitalised there |
| Where it shows | What `yardd` writes to the owner: card titles and texts, alerts and their notifications, and push notification titles. A sentence gets the label when it is written and keeps it: nothing is replaced when read, so a later name rewords nothing already stored. An alert that goes to a role first keeps ids until the owner's card of it is written, which has the names of that moment. The line that ends an alert follows the same rule: names on the owner's card, ids in the role's thread |
| Where the id stays | Addressing, `--to`, tokens, routes, stored records' role fields, events, the CLI's output (`yard role name` echoes what it set), lines written to or read by roles, and a text that goes to both the owner and a role, such as the owner's card of an alert a role handed on (the role is a member of its thread). A card's buttons name a role by its id |

The role names list in a role's fixed part (roles.md section 6, part 1a) is the one place a role reads a name: its lines keep the id, and the list gives the name beside it.

The app shows the label too, and reads a name typed after `@` (app.md, Role names).
