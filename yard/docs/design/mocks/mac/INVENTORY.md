# Yard console mocks: what the final files draw

This covers the files in this folder. It lists only what the HTML, CSS and JS draw. Words in quotes appear on screen exactly as quoted. Section 8 lists the sample data.

Tokens shared by every page: `--owner` #1E5A44, `--lamp` #F2B705, `--lamp-soft`, `--tick` #2563C9, `--rule`, `--quiet`, `--sheet`, `--card`. Each page also has a `prefers-color-scheme: dark` block.

## 1. Mac shell (cards-shell.js, mock-mac.html)
### Frame
- `#app` is a grid: a 248px sidebar and a `minmax(0,1fr)` card. Padding is 8px 8px 8px 0; the gap is 8px.
- `#app.two` adds a third column of `var(--tw, 560px)`. The Tickets side card and mock-mac's thread both use it.
- mock-mac only: The sidebar can be dragged from 180 to 340px (default 248). The channel column is at least 320px. The thread column defaults to 520px (`?tw=` sets it) and is at least 460px. The drag handles are the 8px gaps. On hover each shows a 2px `--owner` line.
### Left column, top to bottom
1. Traffic lights, in a strip 38px tall.
2. Brand: "Yard" (17px bold), then a health link holding an 8px dot. The dot is #2E8B57 running, #D19A00 paused, #C0392B down. When not running, the word "Paused" or "Down" follows the dot. Its title is "System: Running" (Paused or Down).
3. Search: a capsule button (radius 18) reading "⌕ Search", with a kbd "⌘K".
4. "Inbox": a "!" glyph and a `--lamp` badge with the needs-you count ("2").
5. "Channels" heading (12px bold, quiet), with a "+" titled "New channel". The "+" is at opacity 0 until the heading is hovered. `?plus=1` in mock-mac shows it all the time. Rows (each with a "#"): "general"; "fiber" (badge "1", bold); "console" (bold); "flaky-tests"; "box-install" (muted, quiet).
6. "Direct": each row has a 20px rounded-square mark (radius 5) with the role's initial, and an 8px green presence dot at the bottom right on live roles. "Surveyor" (badge "1", live); "Flywheel" (bold, live); "Switchyard"; "Coordinator" (live); "Design" (live)
7. "Yard": "▤ Tickets", with a plain quiet count "132" (no badge); "◎ System", which adds dot + word only when not running; "▥ Reports"
- `?home=b` (mock-mac) adds a "⌂ Home" row.
- There is no gear and no Settings entry anywhere in the Mac shell.
### Rows and badges
- A row is at least 30px tall, radius 7, 15px text.
- The selected row is `--owner` with `--owner-ink` text. An unread row is bold.
- A badge has a `--lamp` background, radius 9, 12px bold text.
### The card (`.pane`)
- 1px rgba(0,0,0,.1) border, radius 14, `--sheet` background.
- Header `.top`: 52px tall, padding 0 18px. Title: `<b>` at 17px, `<small>` at 13px quiet. Controls sit at the right. It gets a `0 1px 0` shadow line only once its content scrolls.
- Controls: `.ib`: a 30px icon button. `.pill`: a capsule, 13px. `.cap-in`: a capsule input. `.seg`: capsules; the selected one is `--owner` and bold.

## 2. Mac chat (mock-mac.html)
### Channel card
- Header: "#console", sub "5 threads, 1 needs you", and "⋯" (menu: "Mute channel", "Channel details").
- The column is capped at 860px.
- Day lines are centred between two rules: "Saturday 6 December", "Sunday 7 December", "Today".
### An entry
- Avatar: 34px, radius 8, the role colour with its initial.
- Header line: bold name, then the time (12px, quiet). A needs-you entry adds the chip "Needs you" (`--lamp-soft`, 12px bold).
- Title: none by default. `?title=1` adds a 16px bold title (clamped to 2 lines) above a small name/time line.
- Body: Markdown, clamped to 8 lines. A needs-you entry is not clamped. "Show more" / "Show less" (13px, weight 600, `--owner`) shows only when the text is cut.
- Reply line, in order: up to 3 role marks (20px), then "+N"; bold `--owner` "N replies" or "1 reply"; quiet "Last reply <time>"; a 7px `--tick` unread dot
- Hover toolbar: "+1", "👍", "👀", "☺︎+", "💬 Reply in thread", "↪︎ Forward", "⋮ More".
- "More" menu: "Quote" Q (only with a selection), "Reply" R, "Copy text" ⌘C, "Copy link", "Share…".
- The emoji picker is a 16-emoji grid. Reactions are 24px pills; the owner's own has a `--tick` border.
- Box: the rich box of app.md (The box on the Mac). A rounded rectangle (radius 10) in three rows: formatting (Bold, Italic, Strikethrough | Link | Numbered, Bulleted | Quote | Code, Code block), the rich field, and controls (+, Aa, emoji, @ at the left; Send as an up arrow at the right, dimmed while empty). Aa hides the formatting row and is remembered. Typed Markdown converts as typed; @ or `@role` puts a role pill in the text and shows "Also sends to **Role**". Placeholder: "New thread in #console", or "Message Surveyor" in a direct. `?demo=1` fills the first box with a formatted draft; `?md=1` shows under each box the Markdown a send would carry.
### Thread card
- Header, left to right: "Thread" + small "# console" (with a space); member faces: 24px circles overlapping −5px, plus a count; "⋯" (menu: "Rename", "Move to…", "Summarise", "Mute", "Mark done"); the expand button; "×", which closes the card
- Expand button: Titled "Expand thread to the channel's width"; expanded, "Collapse thread". Expanded, the channel card is hidden and the thread is centred at 860px. `?full=1` opens it expanded.
- First line: "About Console 21. Continues from “The phone's bars feel heavy”."
- Done line: "Yard marked this thread done when Console 19 merged. A reply reopens it."
- Question card: a 3px `--lamp` left border and option buttons. The recommended option has an `--owner` border.
- Box placeholder: "Reply", or "Reply (reopens the thread)" when done.
### Inbox
- Header: "Inbox", sub "2 need you, 2 unread".
- Sections (13px bold quiet headings): "Needs you", then "Unread".
- A Needs-you entry shows its place ("#console", "Surveyor") and is drawn in full.
- An Unread entry is clamped to 2 lines, plus a 13px "Name: last text" line. It has no unread dot.
### Titles
- Only `?title=1` entries carry a title.
- Channel entries, inbox entries and replies have none.
- The thread card's header says "Thread".
### Avatars
- Role marks are rounded squares: 34px/radius 8 on entries, 20px/radius 5 in the sidebar and reply line.
- Thread member faces are 24px circles.
- The glyph is the first letter of the name ("You" for the owner); yardd's is "◆".
- Colours (`COL`, identical in shell, mac and phone): owner #1E5A44; surveyor #2F5DA8; flywheel #7B3FA0; switchyard #B5452B; coordinator #B4306A; design #8A6A00; yardd #66736C
### Signals
- Bold row = unread.
- Lamp badge with a number = needs-you count (channels, directs, Inbox).
- Plain quiet number = Tickets "132" only.
- Blue 7px dot = an unread thread's reply line.
- The System and Between-roles places are stubs.

## 3. Phone (mock-phone.html)

Bars are glass and float. `.ib` buttons are 44px, radius 22.
### Home
- Top bar: a small "Yard" pill after 44px of scroll, and a gear (aria-label "Settings") at the right.
- Large "Yard" h1 (28px), with a health dot + word.
- No search field on Home; search is a tab.
- "Channels" with an always-visible "+" (44×32) that opens #new.
- Channel rows: sorted hot first (needs you or unread), then by last activity; six show; "⌄ More channels" / "⌃ Fewer channels" toggles the rest
- "Direct" rows with role marks.
- "Yard": "▤ Tickets" with "132"; "∿ System" with dot + word always shown, including "Running"; "▥ Reports"
- Rows are at least 44px tall.
- Settings stub: "Devices and passkeys, backups, recorded answers, settings, and the stopping controls."
### Bottom
- A round 52px "+" (New thread), on Home only.
- Capsule tab bar: "Home", "Inbox", "Tickets", "Search". Icons 22px, labels 10px; the selected item is `--owner`. Inbox has a needs-you badge. Home has a status dot only when not running.
### Channel and thread bars
- Channel bar: back "‹" (28px, `--owner`), a title pill ("# slug" with a quiet "#", sub "N threads, N needs you" or "Direct"), "⋯".
- Thread bar: back, "Thread" + small "# slug", "⋯". No expand, no close.
### Box and entries
- Box: a glass capsule (radius 22, min-height 44), 16px textarea.
- Placeholders: "New thread in #slug", "Message Role", "Reply".
- Entries clamp at 8 lines. "Show more" is 14px, with a 32px min-height.
- Inbox unread rows: 2 lines plus the last line. Empty texts: "Nothing waits on you.", "All read."
### Search
- A capsule field reading "Search".
- Chips: "All" (on), "Conversations", "Tickets", "In ▾" / "In: #slug ✕", "From ▾".
- Empty texts: "Type at least two letters.", "No threads or tickets match…".
### Long-press sheet
- Emoji: 👍 ✅ 👀 🎉 ❤️ 🙏, plus "☺︎".
- Actions: "Reply in thread", "Forward", "Copy text", "Copy link", "Share".

## 4. Tickets (mock-tickets.html)
### Header row
- "Tickets", then tabs: "Open 132" (on), "Running 9", "Parked 8", "Done 301".
- At the right: "⌕ Filter" (a 180px capsule), "State ▾", "Labels ▾", "Milestone ▾", "Kind ▾", and the sort pill.
- Container widths: ≤1080px: the filter is 120px. ≤920px: Labels/Milestone/Kind become "Filters ▾". ≤760px: the tabs become "Open 132 ▾" and the filter becomes a "⌕" icon.
### State pill: legend and filter
- `?menu=state` also opens it. Menu: "All states 132", a rule, then "Running", "Parked", "Ready", "Blocked", "Held", each with its mark and count.
- Choosing a state filters the list. The pill then shows that state's mark and name, with an `--owner` border.
- "Labels", "Milestone", "Kind", "Filters" and the sort pill open no menu.
- The sort pill reads "Newest first" (flat) or "By milestone" (grouped).
### A row
- An 18px mark column, padding 14px 20px, hairline below.
- Line 1: the title, weight 500. It wraps and is not clamped.
- Line 2 (13px, quiet): "t-N", age ("5h ago"/"3d ago"), "#PR" (running/parked only), the milestone (flat list only; "no milestone"), chips.
- Right column (13px, quiet, nowrap, spans both lines): parked: "parked for <role>: <reason>, <age>", in `--lamp-ink`; held: "held until <d Mon>"; blocked: "waits on t-N"; running: "<step> on the Mac|the box" (steps: "building", "in review", "waiting on CI", "checking", "fixing round 1"); ready: nothing
- Hover tints the row; the open row is `--owner` 9%.
### State marks (12px circles; tooltip = state name)
- Ready: a grey 2px ring.
- Running: a `--tick` ring with a centre dot.
- Parked: a solid `--lamp` disc.
- Held: a dashed grey ring.
- Blocked: a `--bad` ring with a 6×2px bar.
### Chips
- 18px tall, 11px text, capsule, 1px border.
- Order: "urgent" (amber), free labels (green-grey), "bug" (red).
### Grouped list (`?group=milestone`)
- Groups: "1-holds-up", "2-fiber-on-box", "chat", "panels", "app", "later", "No milestone".
- Group header: a "▶" chevron in the mark column, the bold name, small "N of M done" ("N open" for No milestone), and a 160×4px progress bar (none for No milestone).
- The first two groups are open.
- Order within a group: parked, running, ready, blocked, held; then urgent, normal, low; then id.
### Flat list (the default)
- Newest id first.
- Ends "301 done tickets continue below, newest first".
### Side card (`?open=t-N`, or a click on a row)
- `TICKET.card(..., {narrow:true})` in the third column; see section 5.
- Header: "t-N", "⤢" (title "Open as a page"), "⋯" (Ticket actions), "✕" (Close).
- Other ids show their title and "Only t-428 and t-49 have a document in this mock."

## 5. One ticket (ticket-doc.js, mock-ticket.html)
### The page
- One card. Header: "← Tickets" (14px quiet back link), "t-49", "⋯".
- Parameters: `?t=49` (default) or `?t=428`; `?state=parked` (49); `?all=1` opens every phase.
### Zones
- A container query on the scroll area.
- At 900px and wider: main `minmax(0,680px)` + a 240px rail, gap 40px, centred as a pair; areas "hd rail" / "bd rail"; the rail is sticky
- Under 900px: one 680px column, ordered head, rail, body.
### Head
- h1 24px, weight 650.
- Status block: a 22px mark; the sentence, 16px weight 500; an optional second line (14px quiet) under the sentence text; buttons at the right
### Status by state
- Merged (t-49): green disc with a check; "Merged 3 Dec after 2 review rounds."; no second line.
- Running (t-428): `--tick` ring with a dot; "Checking the fix from review round 1, on the Mac."; "Started 09:12".
- Parked (`?state=parked`): The block is filled `--lamp-soft`, with a 4px `--lamp` left border. Mark: a lamp disc with "!". "Parked for flywheel: the job failed at the check."; Second line, in `--lamp-ink`: "The local check failed after the fix, on 6e76fe9. Parked since 01:36, nobody has answered yet."; Buttons: "Unpark" (primary) and "Answer". The status block holds the only actions.
### Rail facts, in order
- Label 12px quiet over value 14px: "State"; "Milestone" (a link); "PR" (a link); "Review" ("N round(s)"); "Cost" ("4 jobs, $3.10", or quiet "8 jobs, not recorded"); "Labels" (12px chips); "Threads" (one link per line); "Filed" ("<role>, <d Mon>")
- Then a quiet link row: "Changes", and "Issue #218" on 49.
- At 900px and wider the facts stack with 16px between them; under 900px they form a 2-column grid.
### Body and sections
- The body is 15px/1.55.
- Each section has a hairline above, 32px margin, 32px padding. h2 is 17px weight 600 with a quiet small count.
- "Done when" with "<n> of <m>": Boxes are 18px rounded squares. A met item is green "✓" with the tooltip "Claimed by the builder, confirmed in review round 2". An unmet item is empty.
- "Activity" with "N steps, N failures" ("1 failure"), and the link "Expand all".
### Activity
- One 2px line runs through the marks.
- A phase is a `<details>`. Summary row: a 22px mark, the name (14px weight 600) with a quiet outcome, the time range (13px), a chevron.
- Phases drawn: "Filed", "Build", "Review round 1", "Fix", "Review round 2", "Merged".
- Phase marks: Filed: "+" in a grey ring; done: a grey ring with a check; current: the running ring; parked: a lamp "!"; merged: a green disc with a check
- Folding: a phase opens when it is current or holds a failure, finding, park or running step. The rest are folded. `?all=1` or "Expand all" opens all.
- Steps: 13px quiet, with a 6px dot and a 12px time at the right.
- In ink (these stand out): Failure: a red-ringed "✕" and a "log" link. Park: a lamp "!". Running step: the running ring. Finding: "Review found 1 problem" and a card with the severity chip ("P2"), the file in code, the text, and a quiet resolution. Role action: an 18px square role mark, the bold role name, what it did, and a note card.
### Narrow form (the Tickets side card)
- Padding 8px 22px 44px; h1 21px; no back link.
- The rail becomes a panel 20px below the head: a 4.5% ink tint, radius 12, padding 14px 16px; labels 11px, values 13px, in a 2-column grid
- The body sits 28px below.

## 6. Reports (mock-reports.html)
### Card layout
- Header: "Reports" + the small report name.
- Inside: a 230px list on the left (hairline at its right) and the report beside it (`.col` max 760px).
- The header hairline follows the report's scroll.
### The list
- "Standing": watch mark, "Yard", "At risk, coordinator, today 16:00"; good mark, "Fiber", "On track, flywheel, today 14:30"
- "Weekly": "The week", "1 to 8 Dec: flow, parks, spend".
- `?r=yard` (the default), `?r=fiber`, `?r=week`.
### A standing report (Yard)
1. Title "Yard", 22px bold.
2. Byline (13px quiet): "Written by the coordinator, who owns yard's health, today 16:00. Numbers are live from yard."
3. Verdict: a tinted capsule (a watch triangle + "At risk", or a good check + "On track"; 13px bold), then the sentence at 20px weight 500.
4. Path strip: four numbered steps. The current step has a filled `--owner` circle and a "here" tag; the others are grey rings. Yard's: "Yard holds itself up" (35 of 53 done), "Fiber runs on yard on the box", "The trial", "The switch".
5. "Findings" (13px weight 600, quiet). Each finding is a `<details>`; `?f=N` opens the Nth. Its summary: an 18px mark: good = a green disc with a check, watch = an amber triangle, bad = a red disc with "!"; the claim, 15px weight 600; at the right, a figure: a bold number with a small unit, and sometimes a 60×18px grey sparkline with its last point marked; a chevron; under the claim, a 13px quiet "Doing: …" line with ticket links ("Nothing to change." when good; an amber "Nothing filed yet: …" can follow)
6. Opening a finding shows: a paragraph that ends with what changes the judgement ("This moves to watch once …" / "This turns bad if …"); a 12px evidence head, then a table, line chart, bar list or 28px stats
7. Folded detail: three `<details>`, each with a chevron, a bold quiet name and a quiet summary. "Milestones": a table of Milestone | Done | bar | Open bugs, plus a note. "Next up": a numbered ticket list; "urgent" in small text. "All numbers": Measure | Value | Period.
- Sample values carry a small "sample" capsule ("Not stored yet; an illustrative value").
- Fiber has the same parts: byline "Written by flywheel, who owns Fiber's health, today 14:30. Every figure is sample in this mock.", "On track", three findings.
### The weekly report (`?r=week`)
- Header sub: "The week, 1 to 8 Dec". A `.seg`: "This week" (on), "30 days", "90 days".
- Lead: four 17px sentences (flow, median, parks, spend).
- h2 sections (15px), each with a quiet caption: "Merged and filed": paired bars, key "Merged"/"Filed". "Parks, by cause": stacked bars, key "Builder questions", "Failed jobs", "Conflicts with main", "Stuck findings", "Other". "Spend": "$N" bars. "Review findings, by cause": caption only.

## 7. System (mock-fuel.html, R19)
### Card
- Header: "System" + small "running" / "paused" / "down".
- `.sys` max 860px, padding 22px 28px 56px. Every status-block line starts at the left edge.
- Parameters: `?sys=paused|down`, `?box=down`, `?work=parked|waiting`.
### Glyph family
- 16px; 22px in the status sentence. Tooltips in brackets: good: a disc with a check ("Fine"); watch: a triangle with "!" ("Watch"); bad: a disc with "!" ("Down"); pause: a grey disc with bars ("Paused"); stale: a hollow grey ring with a check ("Last known, not current")
- Light: #2E7D4F / #F2B705 / #B4412F. Dark: #5BC48A / #F2B33D / #F0605A.
### Status sentence (18px, weight 500)
- running (watch): "Yard is running, with one thing to watch: reviews cannot finish until t-483 merges."
- paused (pause): "Yard is paused: the owner paused it for a yardd deploy at 16:30. Nothing new starts; running jobs finish." + a primary "Resume".
- down (bad): "yardd is not answering since 16:42. Nothing is running."
### Strip (13px, gaps 6×20px, items nowrap, glyph then text)
- running/paused: "yardd up 3 h", "main green", "backup 12 min ago", "2 machines connected" (bad "1 of 2 machines connected" under `?box=down`), watch "flywheel silent 2 h 40 min".
- down: quiet "Last known at 16:42", then stale "main green", "backup at 16:30", "2 machines connected" (all quiet).
- Down adds: "Start it on the Mac with `yard up`. The 6 running jobs pick up where they left off."
### Facts line
- 12px quiet: "Version 91e0d53, deployed 13:50 by switchyard. Database 412 MB."
### Needs attention
- A card 24px below: rule border, radius 12, rows padded 10px 14px with hairlines between.
- Row: a 22px glyph, the title (weight 500), a 13px quiet line, a chevron.
- Empty: "Nothing needs attention." Absent when down.
- Rows: `?box=down` first, bad: "The box is not connected since 16:42" / "Its 5 lanes are idle; their tickets wait."; watch: "Reviews cannot finish" / "t-483 fixes it; the coordinator reviews and merges it by hand. 5 tickets are parked behind it."; watch: "Claude's weekly quota runs out Thursday evening, two days before it resets" / "Yard is sending builds to Codex first."; watch: "All 6 lanes on the Mac are taken; 5 tickets wait for one" / "t-300, t-310, t-317, t-326 wait for a lane; t-196 waits on its park."
### Sections
- Hairline above, 28px margin, 22px padding. h2 16px weight 600 + a 13px quiet summary.
- Down: the content below each h2 is at opacity .5, and the summary gains ", as of 16:42".
### Machines ("2 connected" / "1 of 2 connected")
- Columns (px): "Machine" 96 | "Lanes" 168 | "Builds" 64 | "Jobs" 88 | "Disk" 116 | "Memory" 108 | "Worker" auto.
- Headers 12px quiet; rows 40px with hairlines.
- Machine: an 8px green dot (title "Connected") + the bold name.
- Lanes, Builds, Jobs: dots only, 8px with a 4px gap. Filled green (#3E9A63) = in use; a hollow ring = free. Filled dots turn amber (#D99A06) only when tickets wait for that resource, followed by quiet "+N waiting". Tooltip and aria-label: "U of C lanes in use, N tickets waiting".
- Disk: glyph + "N GB free". Watch under 2× the floor, bad under the floor. Tooltip: "Floor: 20 GB free". Glyph tooltips: "Within twice the 20 GB floor" / "Under the 20 GB floor".
- Memory: glyph + "N GB free". Watch under 20% free, bad under 10%. Tooltip "N% free".
- Worker: quiet "91e0d53, 4 threads".
- Disconnected (`?box=down`): a bad glyph, the name, then red "not connected since 16:42" across the cells.
### Work ("6 running, 11 parked, 5 waiting")
- `.seg` at the right: "Running 6", "Parked 11", "Waiting 5".
- Rows 13px; the id column is 58px and nowrap; titles wrap.
- Columns by tab: Running: id | title | step | "the Mac" | elapsed (right). Parked: id | title | "job failed" / "CI failed" / "stopped" | role | age. Newest park first. Waiting: id | title | why ("all lanes on the Mac are taken", "stopped by its park: unpark it first").
### Fuel ("1 of 6 runs out before its reset")
- Columns: name (bold, 112) | "N% left" (78, bold at risk) | runway (236) | outcome | quiet "resets <day>".
- Runway: 220×6px, radius 3, a `--track` background, spanning now to the reset. When the quota lasts, the fill is green to the end. When it runs out early, the fill is amber up to the stop, followed by a hatched gap, with a watch glyph at the stop ("Runs out here"). Bar tooltip: "Runs out <day part>, N days before its reset" / "Lasts to its reset". 11px "now"/"reset" labels under the first row only.
- Outcome: at risk, a watch glyph + amber "runs out Thu evening, 2 days early"; otherwise quiet "lasts, N% to spare".
- Row tooltip: "N% a day over the last 24 hours".
- Sort: spare at reset, ascending: Claude, OpenCode Go, Claude Fable, Muse, Codex, Cursor.
### Down state
- Red sentence, stale strip, the `yard up` line, no Needs attention.
- Both machines keep their last-known cells at .5 opacity: "2 connected, as of 16:42".
- Work and Fuel fade the same way.

## 8. Sample data, not rules
### Shell and chat
- Channel names: general, fiber, console, flaky-tests, box-install; the phone's fillers passkeys, search-index, notifications, docs-site, android-build, backups.
- Badge numbers, which roles are live, "5 threads, 1 needs you".
- All post texts, times and day lines; the "About Console 21…" and done lines.
- Reaction and emoji choices; reply counts.
### Tickets
- Every id, title, state, priority, park reason/role/age, held date and milestone membership.
- Group done counts and the counts "132", "9", "8", "301".
- Labels are derived from a title regex ("flaky", "tests", "area:console").
- PR numbers (500+id; #861).
- Running steps and Mac/box, which are picked by id.
- Every "waits on" target.
### Ticket documents
- Everything in t-49 and t-428: phases, steps, times, hashes, the P2 finding, the coordinator note.
- Costs, threads, "Issue #218", the Done-when items and the bodies.
### Reports
- Every number, claim, ticket, threshold and stage name.
- "35 of 53", "14 Dec", the byline times.
- All weekly figures and chart data, the All numbers table, and the whole Fiber report.
### System
- t-483 and its sentence.
- 16:30, 16:42, "3 h", "12 min", "2 h 40 min".
- 91e0d53, 13:50, switchyard, 412 MB.
- Machine names; lane/build/slot counts; disk 37/129 GB; floor 20 GB; memory; "4 threads".
- Every running, parked and waiting row.
- Every quota figure, rate, reset day and provider.
- "6 running jobs", the Codex routing line, and the page's fixed now (Wed 9 Dec 17:24).
