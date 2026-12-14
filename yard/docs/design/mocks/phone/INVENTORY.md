# Yard console phone mock: what the file draws

This covers one file, mock-phone.html, and its sample data in the fixtures folder. It lists only what the HTML, CSS and JS draw. Words in quotes appear on screen exactly as quoted. Section 13 lists the hash routes and URL options. Section 14 lists the sample data.

The file has no `?bar=` option. The bottom bar has one layout. The only URL options are `?sys=` and `?hold=`.

## 1. Tokens, type and frame
### Tokens
- Light: `--ballast` #E9ECE6, `--sheet` #FBFCFA, `--ink` #1C2A24, `--quiet` #5F6C65, `--rule` #D3D9D1, `--card` #fff, `--lamp` #F2B705, `--lamp-soft` #FCEFC2, `--owner` #1E5A44, `--owner-ink` #F3F8F4, `--tick` #2563C9. `--tint` (rgba(30,90,68,.05)) is declared but nothing uses it.
- Dark (`prefers-color-scheme: dark`): `--ballast` #111613, `--sheet` #161c18, `--ink` #EEF1EC, `--quiet` #93A097, `--rule` #2A332D, `--card` #1B221E, `--lamp-soft` #3A3115, `--owner` #7FC8A4, `--owner-ink` #111613, `--tick` #6F8FF0, `--tint` rgba(127,200,164,.06), and `color-scheme: dark`. `--lamp` does not change.
- Colours that are hard-coded and do not change in dark: health dot green #2E8B57, paused #D19A00, down #C0392B; badge text #1c1c1c; the needs-you glyph on a channel row #9a7400; role mark text #fff; the scrim rgba(0,0,0,.28).
- Role colours (`COL`): owner #1E5A44; surveyor #2F5DA8; flywheel #7B3FA0; switchyard #B5452B; coordinator #B4306A; design #8A6A00; yardd #66736C; any other name #666. The glyph is the first letter of the name ("You" for the owner, so "Y"; "Yard" for yardd, but its glyph is "◆"). The role colours are the same in dark.
### Type
- Body: 15px, line-height 1.45, weight 400, font "Atkinson Hyperlegible Next" (faces for 400 and 700, loaded from a fonts folder next to the file), then system-ui. Times (`time`) and numbers (`.num`) use system-ui with tabular figures.
- Weight 600 is used (Show more, the last-line name), but only 400 and 700 faces are declared. What 600 draws is not known from the code.
- Inputs and textareas are 16px so iOS does not zoom.
### Frame and safe areas
- The viewport tag is `viewport-fit=cover`. `#app` is fixed to the whole viewport (inset 0), a column. Body does not scroll; one `.scroll` area scrolls.
- There is no device frame, status bar or max width. The page fills whatever window it is in.
- Safe areas: the top bar's padding-top is the top inset plus 6px. The foot's bottom padding is the larger of 10px and (bottom inset minus 10px). The box's flat padding (not used, see section 7) adds the bottom inset plus 8px. The long-press sheet's bottom padding is the bottom inset plus 10px.
- The mock always runs in "glass" mode: bars and the foot float over the scroll area. The scroll area gets top padding equal to the bar's height (on Home, the bar's height minus 8px) and bottom padding equal to the foot's height plus 8px.
- Glass surfaces (round buttons, title pill, tab bar, box, plus button): the sheet colour at 72 to 76% opacity, a 20 to 22px backdrop blur with saturate 1.6, a 1px border of `--rule` at 70%, and a shadow (0 6px 24px rgba(20,40,30,.14) on top controls; 0 4px 16px rgba(0,0,0,.15) on the foot's controls).

## 2. Top bar
- Padding: top inset + 6px, 10px at the sides, 6px below; min-height 52px; gap 8px. In glass mode it is transparent, positioned over the content, and passes touches through except on its children.
- `.ib` icon button: 44px tall, min-width 44px, radius 22, 20px text. Pressed: `--ballast` background.
- Back button: "‹" at 28px in `--owner`, aria-label "Back". It sets the hash to the screen's back target.
- Title pill (`.ttl`): a glass pill, radius 22, padding 3px 16px, min-height 44px, content centred vertically, sized to its text. Title is bold 16px (one line, ellipsis); the sub line is 12px `--quiet`. The "#" before a slug is a bold quiet `.hs` with 3px right margin.
- The "scrolled" shadow is never drawn (the code applies it only when not in glass mode).
- Home's bar differs: see section 3.

## 3. Home (`#` or any unmatched hash)
### Bar
- A "Yard" pill (`.mini`, bold 16px, padding 0 14px, 44px tall, radius 22, glass) at the left, invisible until the content has scrolled more than 44px, then fully visible (0.15s fade).
- A gear button at the right (aria-label "Settings", 20px stroke icon), which goes to #settings.
### Body
- Brand row (padding 2px 16px 0): "Yard" as a 28px h1 with 34px line height, then a health button (min 32 by 44px, padding 0 6px, gap 6px, 13px quiet) holding an 8px dot. The dot follows `?sys=`: green running, #D19A00 paused, #C0392B down. The words "Paused" or "Down" follow the dot; for running there is no word. aria-label is "System: Running", "System: Paused" or "System: Down". It goes to #system.
- Section headings (12px bold quiet, margin 16px 16px 2px, min-height 28px; the first has 12px extra top margin): "Channels", "Direct", "Yard".
- "Channels" has a "+" button at its right (aria-label "New channel", 20px, 44 by 32px, radius 7, right margin -12px, always visible). It goes to #new.
- There is no search field on Home and no "Inbox" row. Search and Inbox are tabs.
### Rows (`.it`)
- Min-height 44px, radius 7, padding 4px 8px, gap 10px, margin 0 8px (width 100% minus 16px). The text is one line with an ellipsis. Pressed: `--owner` background with `--owner-ink` text (the glyph and count turn `--owner-ink` too). There is no selected state.
- Leading glyph cell is 20px wide, centred, bold, quiet.
- An unread row has a bold name.
- Badge: `--lamp` background, #1c1c1c text, radius 9, padding 0 6px, 12px bold, min-width 20px, centred.
### Channel rows
- Glyph "#", name, a badge with the needs-you count when above zero. A channel with needs-you also has its "#" glyph in #9a7400.
- Order: channels with needs-you or unread first, then by last activity, newest first; a channel with no activity sorts last. General is included in this list as "general".
- Six rows show. When there are more, a seventh row reads "More channels" with glyph "⌄"; when open, it reads "Fewer channels" with "⌃". It gets a `muted` class that has no CSS rule, so it looks like any other row. Toggling keeps the scroll position.
- With the sample data, the first six are general, identities, eval, console, flaky-tests, fiber-cutover.
### Direct rows
- A 20px role mark (radius 5, 11px bold white letter, role colour), then the role name, then a badge if needs-you. There is no presence dot. Rows go to #c/@role.
- "Surveyor", "Flywheel", "Switchyard", "Coordinator" (bold, unread), "Design".
### Yard rows
- "▤" "Tickets" with a plain quiet "132"; goes to #tickets.
- "∿" "System" with a quiet 13px count cell holding a dot and the word "Running", "Paused" or "Down" (always shown, including "Running"); goes to #system.
- "▥" "Reports"; goes to #reports.
### Foot
- Round plus button (`.fab`): 52px circle, glass, a 22px "+" in `--owner`, aria-label "New thread", at the right above the tab bar, on Home only. It goes to #new.
- Then the tab bar.

## 4. Bottom tab bar (every screen)
- The bar is a glass capsule: radius 30, padding 4px 6px, with four equal buttons. On Home it sits under the plus button; on a channel or thread it sits under the box.
- Order, left to right: "Home", "Inbox", "Tickets", "Search".
- Each button: min-height 48px, radius 24, a 22px icon over a 10px label (13px line height), quiet. aria-label is the label.
- Selected: `--owner` colour, bold, background `--owner` at 12%, and the icon drawn filled: the same shape with its body filled in `--owner`, and its inner lines (the house's door, the inbox's tray, the ticket's lines) cut out in the pill's colour; the magnifier fills its lens and keeps its handle a stroke. Unselected icons stay outlines. Each tab ships both forms, from the same paths.
- Which tab is selected: Inbox for #inbox, #c/needs, or a thread opened from the inbox; Tickets for #tickets; Search for #s and #s/...; Home for everything else (channels, threads, #system, #settings, #new, #reports).
- Inbox shows a badge (`--lamp`, 11px bold, 17px min-width, 16px line height, radius 9, 1.5px border in `--sheet`) at the icon's top right with the needs-you count. With the sample data it reads "3". No badge at zero.
- Home shows an 8px dot (1.5px border in `--sheet`) at the icon's top right only when the system is not running: #D19A00 paused, #C0392B down.
- Tapping a tab goes to #, #inbox, #tickets or #s.

## 5. Channel (`#c/<slug>`) and direct (`#c/@<role>`)
- Bar: back "‹" (to Home), title pill, "⋯" (aria-label "Channel actions"; it does nothing).
- Channel title: "#" then the slug; sub "N threads" ("1 thread"), plus ", N needs you" when above zero. Direct title: the role name; sub "Direct".
- The scroll area opens at the bottom. Threads run oldest first, one entry each. A channel with none shows "No threads yet." (centred, quiet, 32px 16px padding).
- Day lines: 12px quiet, centred between two 1px `--rule` lines, margin 16px 16px 4px. The text is "Today" when the post's date is the real current date; otherwise a long weekday, day and month from the browser locale (for example "Tuesday 2 December" in an English locale). The format depends on locale and is not fixed by the code.
- Box: see section 7. Placeholder "New thread in #<slug>" or "Message <Role>".
### An entry (`.ent`)
- Padding 8px 16px, gap 12px. Avatar: 34px, radius 8, role colour, 14px bold letter.
- Header line (baseline aligned, gap 8px): bold name, then the time (12px quiet, hours and minutes only in a channel). A thread that waits on the owner and is open adds the chip "Needs you" (`--lamp-soft`, radius 5, padding 0 6px, 12px bold).
- Body: the thread's first post as Markdown (bold, inline code, bullet lists). It is clamped to 8 lines unless the thread needs the owner. "Show more" appears under it only when the text is cut (14px, weight 600, `--owner`, 32px min-height, padding 6px 0); it toggles to "Show less".
- There is no title line. The thread's title is not drawn in a channel.
- Reactions row, if any (section 8).
- Reply line (only if the thread has replies; 13px): up to three 20px role marks (the thread's members, minus the first poster, no duplicates), then "+N" in quiet if more; bold `--owner` "N replies" or "1 reply"; quiet "Last reply <time>"; a 7px `--tick` dot when the thread is unread. The time is the clock time for today and "<Weekday> <time>" for other days.
- Tap goes to #t/<id>. Pressed or held: background `--owner` at 9%. Text selection and the iOS callout are off.

## 6. Thread (`#t/<id>`)
- Bar: back "‹", pill with "Thread" (bold) over a small line "# <slug>" ("#" then a space then the slug; "general" for a thread with no channel), and "⋯" (aria-label "Thread actions"; does nothing). There is no expand button and no close button.
- Back goes to #inbox when the thread was opened from the inbox, to the last channel opened, or otherwise to the thread's channel.
- Posts are `.post` rows laid out like entries (34px avatar, bold name, 12px quiet time, Markdown body with no line clamp, no "Show more"). A post from the same sender within 10 minutes of the one above joins it: no avatar (height 0), no header, no top padding.
- Posts with no text and no question are not drawn.
- Event lines (`.ev`): 13px quiet, padding 2px 16px 2px 62px, as sentences. Examples from the data: "Surveyor put this in Identities and added design.", "Coordinator reviewed the change and is holding the merge for your answer." A line like "design added by owner" is rewritten as "Owner added design." with role words capitalised (the owner shows as "Owner" in this rewrite, not "You").
- Question card (`.qc`): 1px `--rule` border, 3px `--lamp` left border, radius 8, padding 8px 12px, margin 6px 0, `--card` background. Context lines are 13px quiet. Option buttons wrap in a row (gap 6px): 1px `--rule` border, radius 7, `--sheet` background, padding 5px 10px, text "<key>. <label>" (for example "A. Create them now"), and " (recommended)" added on the recommended one, which also has an `--owner` border. The buttons do nothing when tapped.
- Box placeholder: "Reply". There is no "reopens" variant, and no done line or "About" line.
- Long-press on a post opens the sheet (section 9).

## 7. The composer (box)
- A glass capsule: radius 22, min-height 44px, padding 4px 4px 4px 16px, gap 6px, items centred, `--card` at 76% with a 20px blur.
- Textarea: 16px, one row, 22px line height and height, no border, grows as you type up to 40% of the window height. aria-label equals the placeholder.
- "Send" button: `--owner` background, `--owner-ink` text, bold, 32px tall, radius 16, padding 0 12px. At 35% opacity while the box is empty, full when it holds text. It has no action in the code.
- The box sits in the foot above the tab bar, with 8px between.
- Superseded for the app by app.md (The box on iPhone): a + menu holds Photo and File, and the focused box grows into a full-width card with the controls under the text and the tab bar hidden. This mock still draws the older box.
- No "@role" hint line exists in this file.
- Placeholders by screen: "New thread in #<slug>", "Message <Role>" in a direct, "Reply" in a thread.

## 8. Reactions
- A row under the body, 4px above, gap 4px, wrapping. Each pill is 26px tall, radius 12, 13px, padding 0 8px, `--card` background, 1px `--rule` border, holding the emoji and a count. The owner's own has a `--tick` border and a `--tick` 10% background. Its tooltip lists names ("You", "Design", ...).
- Tapping a pill toggles the owner's reaction.
- Sample reactions: key p1179 has 👍 from design and surveyor; p1183 has ✅ from surveyor and 👀 from the owner; p10 has 👀 from design. Keys are "p" plus a post id; on an entry the key is the thread id.

## 9. Long-press sheet and toast (`?hold=`)
- Opens on a 480ms press on an entry or post (cancelled by moving over 8px or lifting), or on the context-menu event. The held item gets the 9% owner tint.
- `?hold=<key>` opens it at load on the element whose key matches, for example `?hold=p10` on a channel or screen that draws thread 10's entry. Nothing opens if the key is not on that screen. The hold is applied on each route change.
- Scrim: covers the window, rgba(0,0,0,.28). Tapping it closes the sheet.
- Sheet (aria-label "Post actions"): `--card`, radius 14 14 0 0, padding 8px 8px (bottom inset + 10px), shadow 0 -8px 28px rgba(0,0,0,.16). A grab bar 36 by 5px, radius 3, `--rule`.
- Emoji row (space-between, padding 4px 4px 8px, a 1px `--rule` line below): six 44px round buttons on `--ballast`, 21px emoji: 👍 ✅ 👀 🎉 ❤️ 🙏, then "☺︎" (aria-label "More reactions"). One the owner already used has an inset 2px `--tick` ring.
- Actions (rows 48px min, 16px, radius 8, padding 0 12px, gap 12px, a 22px quiet glyph): "💬 Reply in thread", "↪︎ Forward", "⧉ Copy text", "🔗 Copy link", "⇪ Share". Pressed: `--owner` background. No "Quote" or "More" menu.
- Outcomes: an emoji toggles the owner's reaction and closes. "Reply in thread" opens the thread from an entry, or focuses the box from a post. "Copy text" copies and shows the toast "Copied". The others only show a toast: "Pick a role or channel; a new thread starts there with this post quoted", "Link copied", "Opens the system share sheet: the post as a quote, with its author and place", "Opens the full emoji picker".
- Toast: fixed, 16px from each side, 90px above the bottom, `--ink` background, `--sheet` text, 14px, centred, radius 8, padding 8px 14px, gone after 1.8 seconds.
- There are no other menus in this file. Both "⋯" buttons do nothing.

## 10. Inbox (`#inbox`)
- Bar: back, pill "Inbox" with sub "N need you, N unread" (sample: "3 need you, 4 unread"). No "⋯".
- Section headings (13px bold quiet, margin 14px 16px 2px): "Needs you", "Unread". Empty texts: "Nothing waits on you.", "All read."
- Both sections use entries (section 5) with two differences: the header also shows the place as quiet 12px "#<slug>" ("#general" for a thread with no channel), and the time includes the weekday for other days.
- Needs-you entries are in full (no clamp, with the "Needs you" chip and the reply line). Unread entries are clamped to 2 lines, followed by a 13px quiet nowrap "Name: last text" line with the name in weight 600 `--ink`; their reply line shows no unread dot.
- Each section runs newest last activity first. A thread is unread when its flag is set; threads 50 and 1179 are also forced into this list by the code.
- Tapping an entry goes to #t/<id>.

## 11. Search (`#s`, `#s/<slug>`)
- Bar: back (to Home, or to #c/<slug> when scoped), and a glass search capsule (44px, radius 22, padding 0 14px) with an 18px magnifier and an input placeholder "Search" (type search, aria-label "Search"). The input takes focus on open. The typed text is kept between visits.
- Chips (a row that scrolls sideways; padding 2px 12px 8px, gap 6px; each 14px, padding 5px 13px, pill, 1px `--rule` border, `--card` background): "All" (selected: `--owner` background, `--owner-ink` text), "Conversations", "Tickets", "In ▾", "From ▾". When scoped, "In ▾" is replaced by the selected-style "In: #<slug> ✕", which clears the scope (goes to #s). Only that chip does anything; the others have no action, and no filter by them.
- Empty text under two letters: "Type at least two letters." No match: "No threads or tickets match." or "No threads or tickets match in #<slug>." Results appear 200ms after typing stops.
- Matching: all words but the last must match a whole word; the last word matches as a prefix. It searches thread titles and first posts, only. It does not search tickets, in spite of the chip and the empty text.
- A result row: 34px avatar, bold title with matched words marked (`--lamp-soft` background, radius 3), a line with the quiet "#<slug>" and the last-activity time, and up to 2 lines of "<Name>: <snippet>" (a snippet of up to 140 characters, with a leading "…" when cut). Results sort by title match, then last activity. Tap goes to #t/<id>.

## 12. Stub pages
- Bar: back and a title pill with the title only; body is padded 8px 16px with a 14px quiet note.
- `#system`: "System". Body: "Yard is working on 4 tickets across 2 pieces of work. Nothing is stuck and main is green." then "(The System page as Amendment 13 draws it. Not mocked here.)". This does not change with `?sys=`; only the dot and word on Home, the Home tab dot and the aria-label change. There is no paused or down System screen in this file.
- `#settings`: "Settings". Body: "Devices and passkeys, backups, recorded answers, settings, and the stopping controls." then "(Not mocked here.)".
- `#new`: "New thread". Body: "(Pick a channel or a role, then write.)". There is no picker.
- `#tickets`: "Tickets". Body: "(See mock-tickets.html.)". No ticket list is drawn.
- `#reports`: "Reports". Body: "(See mock-reports.html.)". No report is drawn.

## 13. Hash routes and URL options
### Hash routes
- (empty), or any hash not listed: Home.
- `#inbox` and `#c/needs`: Inbox.
- `#c/<slug>`: a channel, for example `#c/general`, `#c/eval`. A slug with no threads shows "No threads yet." The slug is URL-decoded.
- `#c/@<role>`: a direct (`@surveyor`, `@flywheel`, `@switchyard`, `@coordinator`, `@design`). Only `@coordinator` has a thread.
- `#t/<id>`: a thread. Ids with fixtures: 1, 10, 30, 50, 55, 58, 60, 70, 75, 80, 85, 90, 1179. What an id with no fixture draws is not handled by the code; unsure.
- `#s`: search. `#s/<slug>`: search scoped to a channel.
- `#system`, `#settings`, `#new`, `#tickets`, `#reports`: the stubs in section 12.
### URL options
- `?sys=paused` or `?sys=down`: the health dot and word on Home, the System row on Home, the Home tab dot and the health button's aria-label. Any other value is read as running.
- `?hold=<key>`: opens the long-press sheet on the item with that key, such as `p10` (see section 9).
- No other options.

## 14. Sample data, not rules
### Channels (nav.json, plus code fillers)
- From the data: "eval" (1 open, needs you 1, unread, "Running the eval against 22 small repos."), "identities" (needs you 1, unread), "fiber-cutover", "release-notes" (no activity), "flaky-tests" (a stream kept by switchyard); and "general" (needs you 1, unread). Names, scopes and keepers are in the data but not drawn.
- Eight filler channels added by the code, so that the list passes six: "passkeys", "box-install", "search-index", "console" (unread), "notifications", "docs-site", "android-build", "backups". They have no threads.
- 14 channels in all. Needs-you total 3; "132" and the "Running" word are fixed in the code.
### Threads (threads.json; the number is the id)
- 1 eval: "Create the 22 eval repos now?", from coordinator, needs you, one question with options A and B.
- 10 identities: "Touch ID on every answer", from owner, needs you, 8 replies, members owner, surveyor, design, switchyard, flywheel, coordinator; has event lines and a question.
- 30 fiber-cutover: "Moving the merge queue to the box", from owner, 8 replies, waits on flywheel and coordinator; event lines and a question.
- 50, 55, 58 flaky-tests: "Socket test fails on the box only" (2 replies), "Lane restart test hangs on a slow disk", "Clock test fails near midnight".
- 60 general: "Main is red on fiber", from yardd, needs you, 2 replies.
- 70 general: "Nothing merged for three hours", from owner, unread.
- 75 identities: "Which answer wins". 80 identities: "Sign-in page wording" (closed; still counted in the channel's thread count). 85 identities: "Sign-in page, second pass" (waits on design).
- 90 general (also in the coordinator direct): "How long until the Touch ID prompt is gone?", from owner, unread.
- 1179: "Right, let's sort out where our nightly backups should live". The code adds it to general from its own file (69 posts, long first post, senders design, owner, surveyor and yardd, events "design added by owner" and "surveyor added by owner").
- Channel entries show the first post's text, not the title. Titles show in search results.
- Dates in the data are 29 November to 8 December 2026. Day lines show "Today" only when the real date matches.
### Roles
- Owner (shown as "You"), surveyor, flywheel, switchyard, coordinator, design, and yardd (shown as "Yard", glyph "◆", not a direct). The data also gives each role a mark glyph and colour name (key, crown, pill, flag, arrow); this file does not draw them and uses the colours in section 1.
- Direct rows: coordinator has 1 unread, the rest 0; none need the owner.
