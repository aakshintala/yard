# Design: the app in layers, then in crates

## One-screen plan

- **The problem is spread jobs more than build time.**
  Showing a post, refreshing data, moving between screens and acting on a post are each done in many modules.
  In 14 days 114 of 275 UI changes touched three or more top-level UI modules.
  Moving the same code into crates would leave 186 of 287 changes (65%) crossing a crate boundary.
- **So each spread job gets one owner first, and code moves after.**
  A step is a redesign or a move, never both in one PR.
- **Six library crates and the app**, in this order from the bottom: `client`, `rules`, `device`, `draw`, `core`, `talk`, then `yard-app`, which keeps the other screens.
  Section 5 says which may use which.
- **Rules about what to show live in `rules`**, which has no Rune, so they are tested without a window.
- **Screens reach shared state downwards.**
  `core` holds `State` and navigation and keeps each screen as a trait object.
  A screen opens another by a `Route` value.
  Only the app's list of screens names them all.
- **Do not expect much faster one-line rebuilds.**
  They take 3 to 7 seconds now.
  A split would save about 20% of the lines compiled per change on average (estimate), and nothing for a change to `client`.
  This is the shakiest assumption, so the first move, `client`, measures it and has a stop rule.
- **21 steps**: 13 redesigns and 8 moves.
  None needs a long pause.

Status: design only; no code has moved.
Ticket t-3194.
Read at 2dd61263c on 2026-12-30.
Counts are of that commit.
"14 days" is the 14 days before it.

## 1. What a build costs today

Measured in a build slot on the box (Linux, 28 cores, 30 GB), shared with other jobs, so wall times are noisy.
Peak memory is the largest single process.

| Build | Wall | CPU (user) | Peak memory |
|---|---|---|---|
| Cold `cargo build --locked --lib`, empty target, sources downloaded | 8 min 17 s | 1,936 s | 2.7 GB |
| of which `yard-app` itself | 49 s | | |
| First test build after it, which rebuilds parts of Rune with test features | 4 min 38 s | 943 s | 3.0 GB |
| Library after one line in `ui/thread.rs`, incremental, two runs | 4.0 s, 3.0 s | | 1.1 GB |
| Library after one line in `client.rs`, incremental, two runs | 3.1 s, 3.2 s | | 1.1 GB |
| Tests after one line in `ui/thread.rs`, incremental, two runs | 6.8 s, 6.4 s | | 2.1 GB |
| Tests after one line in `client.rs`, incremental | 6.6 s | | 2.1 GB |
| Tests after one line in `ui/thread.rs`, not incremental | 28.8 s | 43.6 s | 3.3 GB |
| Library after one line in `ui/thread.rs`, not incremental | 11.3 s | 16.7 s | 1.6 GB |

What this says:

- About seven eighths of a cold build is Rune and other dependencies.
  A split does not change that.
- One-line rebuilds are already short.
  What a split can lower is the non-incremental build (a job's first build in a slot, and release), its peak memory, and how much code one change must read.
- Not measured: clippy, release, Mac and iPhone builds.
  Whether CI builds incrementally is UNVERIFIED.

Command for a row: edit one line, then `yard slot run -- sh -c 'cd app && CARGO_INCREMENTAL=0 /usr/bin/time -v cargo test --locked --lib --no-run'`.

## 2. Today's modules and what refers to what

`app/src` is 148,099 lines, of which 65,198 are production code.
`python3 app/module_map.py --at 2dd61263c` prints every figure in this section except the reasons and the target of each name; without `--at` it reads the working tree, so a later step can compare.
It takes a second and compiles nothing.
Its header states the rules, and `LAYERS` in it is the table of layers below.
What it searches:

- Modules: every `.rs` file under `app/src`, named by its path and summed by top-level module (`client`, `ui::thread`).
- Left out: test files, `#[cfg(test)]` items, comments and strings.
- References: each leaf of a `use` tree (`\buse\s+([^;]+);`) and each path with `::` elsewhere (`(?<![\w:.])((?:\w+::)+\w+)`).
  A path is followed from `crate`, `super`, `self`, a child module or a module that a `use` brought in, down the longest run of module names; the next name is the item.
  A path that starts elsewhere is another crate's or a type's, and is not counted.
- Counting: a `use` of an item counts once, and so does each `module::item` path.
  A `use` of a module counts nothing itself.
  A name used bare after its `use`, a method call and a field are not counted, and a glob counts once.
  So these are references in text, not compiler edges.
- Cycles: the strongly connected components (Tarjan) of the graph of top-level modules, with references inside one module dropped.
- Wrong way: references whose target layer is above their own, summed over the table of layers.

**One cycle holds 84 modules and 61,410 production lines**: `client`, `platform`, `pictures`, `ended` and nearly all of `ui`.
Nothing in it can become a crate until references are cut.
Outside it are small leaves: `address`, `bundle`, `flags`, `prefs`, `profile`, `push_key`, `time`, and in `ui` `emoji`, `lines`, `link_cut`, `page`, `pull`, `row_text`.

Most used, by number of modules that refer to them: `ui` 75, `client` 64, `home` 44, `icons` 36, `theme` 32, `thread` 23, `settings` 23, `channel` 22, `signin` 22, `platform` 18, `ticket` 16.

Why so many point at screens: they use something a screen happens to hold.

| Module | What others take from it (references) | Where it belongs |
|---|---|---|
| `ui.rs` | `State` 109, `run` 65, `Screen` 64, `when` 51, `Device` 48, `Fit` 32, `back` 24, `push` 22, `WIDE` 22 | `core`, except `when` (`rules`) and `Fit` (`draw`) |
| `home` | `name` 59, `refresh` 19, `nav_now` 19, `nav` 9, `press_row` 8, `id_name` 7 | names in `rules`, the list of places in `core`, the row in `draw` |
| `settings` | `note` 15, `column` 9, `head` 7, `heading` 6 | the page frame, in `draw` |
| `system_page` | `Mark` 9, `mark` 7, `span` 5, `section` 4 | `draw` |
| `signin` | `refused` 23, `Again` 14, `signed` 6 | `core` |
| `channel` | `Place` 31, `open` 17 | `Place` in `rules`, opening through `Route` |
| `thread` | `open` 16, `refresh` 8 | `Route`, and the shared refresh |

### Today's modules laid on the target layers

Production lines, then all lines with tests.
`screens` and `app` are two layers of one crate, `yard-app` (section 5).

| Layer | Today's modules | Production | All |
|---|---|---|---|
| `client` | `client`, `push_key`, `address`, `time`, `profile`, `bundle` | 7,129 | 11,015 |
| `rules` | `lines`, `link_cut`, `display_names`, `emoji`, `last`, `page_cache`, `row_text`, `pull` | 1,228 | 1,967 |
| `device` | `platform`, `ended`, `pictures`, `prefs`, `flags` | 2,306 | 4,104 |
| `draw` | `icons`, `theme`, `card`, `dialog_surface`, `text_size`, `page`, `tables`, `code`, `mark`, `rich`, `split`, `tabbed` | 4,892 | 8,788 |
| `core` | `ui.rs`, `nav`, `places`, `links`, `signin`, `measure` | 3,454 | 5,144 |
| `talk` | `thread`, `channel`, `conversation`, `post_actions`, `cards`, `owner_cards`, `answers`, `image`, `compose`, `phone_box`, `mac_box`, `attach`, `model_pick`, `moved`, `hide`, `destination_picker`, `new_thread` | 20,316 | 45,268 |
| `screens` | every other `ui` module: `home`, `recent`, `needs`, `search`, `ticket`, `tickets`, `system*`, `session`, `report*`, `settings`, `setting`, `sheet`, `shelf`, `act`, `enrol`, `about` and the rest | 23,568 | 59,030 |
| `app` | `layout`, `mac`, `bar`, `notify`, `page_viewer`, `web`, `main.rs`, and the whole-app tests | 2,305 | 12,783 |

References from the row to the column.
Anything right of the diagonal points the wrong way, 321 in all:

| From \ to | client | rules | device | draw | core | talk | screens | app |
|---|---|---|---|---|---|---|---|---|
| client | 188 | 0 | **7** | 0 | 0 | 0 | 0 | 0 |
| rules | 16 | 0 | 0 | 0 | 0 | **1** | 0 | 0 |
| device | 13 | 0 | 28 | 0 | **2** | **2** | 0 | 0 |
| draw | 26 | 7 | 7 | 43 | **16** | **5** | **1** | 0 |
| core | 32 | 6 | 17 | 18 | 51 | **78** | **62** | **26** |
| talk | 180 | 32 | 44 | 147 | 265 | 537 | **96** | **3** |
| screens | 284 | 10 | 17 | 264 | 417 | 97 | 528 | **22** |
| app | 16 | 0 | 7 | 14 | 23 | 9 | 20 | 3 |

## 3. Recent wide changes

**Rule for the list.**
Of the 14 days' commits, the 15 that touched the most top-level production modules under `app/src/ui`, leaving out format-only changes, dead-code deletion, Rune bumps, colour and glyph sweeps, and moves of comments.
Left out by that rule: 38bb80204, 1c0004a45, 739fa08ab, c5eac5b48, 433287852, a818d0c57, 03b02bf84.

| Change | UI modules | What made it wide |
|---|---|---|
| 791155055 Needs you in Recent (#4796) | 18 | The row, its read and its opening were in `needs`, `recent`, `home` and `bar` |
| 40c5222df Copy on code blocks (#4324) | 15 | One new argument passed through 19 files; `code.rs` had the real change |
| c1f64492f Display names (#2896) | 14 | Every place that writes a role's name |
| 078ba4cdb Mac panes not cards (#2060) | 14 | Each screen draws its own pane |
| 6692d3aa8 Open thread stays (#2074) | 13 | Each `open` chose its own place on the stack |
| ecbfaa732 Settings column (#4272) | 12 | Others draw with `settings`' frame |
| c3ab30f40 Wrap table cells (#3232) | 12 | One argument through 13 files; `tables.rs` had the change |
| 0f32fa83a Recent view (#3864) | 11 | A new screen joins the poll, navigation, rows and unread marks by hand |
| b9cf1d28e Follower opens sheet (#3485) | 11 | A new way to open one screen |
| f79ea038e Reports as a tab (#3385) | 11 | Navigation and refresh of one screen |
| d0900a319 Text size (#1737) | 11 | Size read by each drawer |
| 1fd395347 Crash after a move from a card (#2389) | 10 | Writes land in ten modules |
| 5ada5d580 A place for every screen (#2154) | 10 | Openers across screens |
| 627b12f5d Ticket comments shared (#4888) | 9 | A ticket had its own message list |
| c37b1f6b0 One message list and composer (#4798) | 9 | Channel and thread each had one |

The last two show that giving a job one owner works here: `conversation.rs` now holds the message list for a channel, a thread and a ticket's comments, and `channel.rs` lost 221 lines.

## 4. Jobs spread over modules

Paths are under `app/src/ui/` unless they start with another folder.
Each owner is named with the crate it ends in; until the moves it is a module of the one crate.
The interfaces show the shape; a step may change a name.

### 4.1 Loading, keeping and refreshing data

Search: `grep -rnE 'fn (tick|refresh|reload|pulled|reread|load|read_[a-z]+|land|landed)\b' app/src/ui` and `grep -rn 'enum Read' app/src/ui`.

| Piece | Where |
|---|---|
| `tick`, the timed read | answers.rs:171, session.rs:124, image.rs:566, channel.rs:577, reports.rs:104, shelf.rs:140, thread.rs:836, system.rs:303, report.rs:70, sheet.rs:311, places.rs:549, recent.rs:491, needs.rs:239, ticket.rs:246, search.rs:373, tickets.rs:439, home/reads.rs:67 and `tick_nav` :139, ticket/comments.rs:48, mac.rs:270, `app/src/ended.rs`:323 |
| `pulled`, pull to refresh | channel.rs:564, thread.rs:520, recent.rs:500, home/reads.rs:361; the threshold is pull.rs:4 |
| Read again by request | notify.rs:132, session.rs:100, channel.rs:633, 993, 997, thread.rs:544, 578, 847, system.rs:203, 208, 233, report.rs:43, reports.rs:70, shelf.rs:93, 151, sheet.rs:251, ticket.rs:189, tickets.rs:351, 450, 469, recent.rs:353, 367, 371, home/reads.rs:30, 177, settings.rs:107, system_panel.rs:110, search/named.rs:160, text_file.rs:62, report/week.rs:69, 105, channel/visit.rs:117, 157, 166, ticket/comments.rs:24, thread/comments.rs:23, thread/menu.rs:118 |
| An own loading, ready and failed type | channel.rs:104, home.rs:91, system.rs:77, hidden.rs:19, session.rs:59, sheet.rs:39, ticket.rs:84, system_panel.rs:51, search.rs:63, tickets.rs:65, thread/history.rs:26, text_file.rs:26, shelf.rs:41, thread.rs:175, report.rs:24 |
| `land` or `landed`, with its own check for a late answer | act.rs:231, 271, channel.rs:756, enrol.rs:85, needs.rs:113, new_channel.rs:225, new_channel/edit.rs:155, notifications.rs:145, passkey.rs:59, picture.rs:80, recent.rs:408, search.rs:505, session.rs:136, setting.rs:397, settings.rs:129, 228, shelf.rs:120, signin.rs:383, system.rs:265, 333, system_panel.rs:125, thread.rs:613, 734, ticket.rs:257, ticket/edit.rs:135, ticket/picks.rs:181, ticket_sheet.rs:157, tickets.rs:368, home/reads.rs:340, report/week.rs:83 |
| Kept answers | page_cache.rs, last.rs:44, 57, 139, 144, 164, `app/src/pictures.rs`:54, 84, image.rs:222, 275, 309, mark.rs:66, 102, 111, system_tabs.rs:97 |
| Starting a read | `run`, `read` and `part` in ui.rs:902, 959, 1001. `read` and `part` share one counter for the whole app; other modules keep their own |
| Schedules | thread.rs:71 (5 s), home/reads.rs:12 (10 s), and `poll` in ui.rs:736, which calls about 25 modules by name |

**Change that had to touch them:** ba94856f6 (pull to refresh, #2590), c49b50ddc (#4071), 8152b9352 (the page cache, #4390).

**Owner:** `core::loading`, over a plain value in `rules::loaded`.

```rust
// rules: no Rune, no State
pub struct Loaded<T> { /* value, last error, reading, sequence, failing since */ }
impl<T> Loaded<T> {
    pub fn begin(&mut self) -> Turn;                                    // a later read supersedes this one
    pub fn land(&mut self, t: Turn, got: Result<T, ReadError>, now: i64) -> Landed; // Taken | Late | KeptOld
    pub fn shown(&self) -> Shown<'_, T>;                                // Loading | Ready { stale } | Failed
    pub fn due(&self, now: i64, every: Every) -> bool;                  // schedule and retry
}
// core
pub fn read<T>(st: &mut State, at: Slot<T>, why: Why, get: impl FnOnce(&dyn Fetch, &str) -> Result<T, ReadError>);
```

`Slot<T>` finds the `Loaded<T>` again when the answer lands, or finds nothing when its screen has closed.
`Why` is Opened, Timer, Pulled, Retry or AfterWrite.
Joining a new page to an old one stays with the feature, as a function given to `land`.

**Deleted:** the 15 types, the hand-written late-answer checks, and the per-screen `tick`, `pulled` and `reread` bodies that only start a read.
The two caches' files stay as storage behind `Loaded`.

### 4.2 Navigation

Search: `grep -rnE '\b(push|back|reset|open_place|open_thread|uncover_main)\(' app/src/ui` (34 files) and `grep -rn 'pub.* fn open' app/src/ui`.

| Piece | Where |
|---|---|
| The stack | nav.rs: `push` :6, `focus_opened` :22, `back` :30, `reset` :48, `ticket_card` :101, `open_place` :125, `open_thread` :161, and `rail`, `rail_covers`, `uncover_main`, `sheet_over_thread` |
| Which place is remembered | places.rs: `open` :58, `open_thread` :116, `go_home` :422, `back` :430, `close_thread` :445, `go` :582, `keep_sheet`, `restore_sheet` |
| Opening by link | links.rs `open_place` :160, `ticket_at` :739 |
| Opening from Home | home.rs `open_direct` :450, `keep_place` :480, `open_kept` :503, `open_stub` :573, `go_home` :940 |
| Mac, phone and notifications | mac.rs:138, 310, layout.rs:191, 226, bar.rs:267, system_panel.rs:150, notify.rs, conversation/host.rs |
| About 30 `open` functions, one or more per screen | act, channel.rs:491 to 526, hidden, image.rs:594, image/face.rs:117, new_channel, no_post, recent.rs:76 to 85, report, reports, search, section, session, settings.rs:69, 84, sheet.rs:159, 169, shelf.rs:421, system, text_file, thread.rs:323 to 332, thread/history.rs:62, thread/post_link.rs:15, ticket.rs:94 to 138, ticket_sheet, tickets |

**Change that had to touch them:** 6692d3aa8, b9cf1d28e, f79ea038e, 5ada5d580, 1fd395347.

**Owner:** `core::nav`, over `rules::route`.

```rust
// rules
pub enum Route { Home, Recent, Channel(Place), Thread { id: u64, at: Option<u64> }, Ticket { id: u64, tab: Tab }, Sheet(RoleId), /* … */ }
pub enum Via { Here, Link, Notification, Kept }
pub fn landing(open: &[Route], to: &Route, wide: bool) -> Move;   // push, replace, beside, over
// core
pub fn go(st: &mut State, to: Route, via: Via);
pub fn back(st: &mut State);
```

`landing` holds the rules now in `open_place`, `open_thread`, `places` and `layout::narrow_target`, as a table a plain test can read.
Leaving a screen calls that screen's own hook, so `nav` stops naming `ticket`.

**Deleted:** the per-screen `open` functions, except the code that builds a screen from its route; `places::open*`; `home::open_*`; `links::open_place`; `mac::open_thread`.

### 4.3 Showing a post, a card, a ticket, and a row about one

Search: `grep -rnE 'conversation::(post|event|activity)|latest_entry|list_row|press_row|home::(name|id_name)|answer_of|ticket_row|park_row' app/src/ui`.

| Piece | Where |
|---|---|
| A post | conversation.rs: `post` :79, `event` :66, `hm` :60, `activity_line` :127, `activity` :138, `model_name` :161; thread/view.rs:11, 289, 303, 332; thread/tick.rs; channel/entry.rs:161, 258, 449; channel/direct.rs:228, 270; channel/rows.rs:149; image.rs:895, 986 |
| A row about a post | home/rows.rs `press_row` :14, `list_row` :39, `owed_entry` :68, `park_row` :183; needs.rs `entry` :469, `two_lines` :599, `latest_entry` :612, `latest_parts` :664, `rows` :843; recent.rs:681, 729, 742; search.rs:677, 751; shelf.rs:306; sheet.rs:473; thread/rail.rs:100, 403; row_text.rs:60 |
| A name | home.rs:282, 287, display_names.rs, links.rs:218 |
| A card | cards.rs (`question`, `answer_of`, `waits_on_owner`, `folded`, `closed`, `refused`, `forms_key`), cards/draw.rs:50, 93, 119, 563, 611, 625, cards/form.rs:100, owner_cards.rs:70 and `header`, `controls`, `sheet_landed`, answers.rs, thread/send.rs:276 to 351, thread/unsure.rs, thread/tick.rs:220, thread/rail.rs:163, needs.rs |
| A ticket | tickets.rs `kind` :288, `priority` :546, `ticket_row` :1048; ticket/head.rs `status` :31; ticket/overview.rs, decisions.rs, runs.rs, tabs.rs; home/rows.rs:183; thread/rail.rs:104; system_page.rs:643; system_work.rs; about.rs |

**Change that had to touch them:** c1f64492f (names), 791155055 and 0f32fa83a (rows), 40c5222df and c3ab30f40 (a post's body), 265036a29 (cards, #2876), d4c122c95 (tickets, #4660).

**Owners:** `rules::{names, post, row, card, ticket}` decide what is shown; `draw::row` and `talk::post` draw it.

```rust
// rules: plain values in, plain values out
pub fn post(p: &client::Post, names: &Names, now: Clock) -> PostView;     // who, when, state mark, body, files, model, event line
pub fn row(of: RowOf<'_>, names: &Names, now: Clock) -> RowView;          // title, second line, time, unread, needs you, badge
pub fn card(c: &client::Card, sent: Option<&Sent>) -> CardView;           // open, waits on you, answered, closed, refused; its words
pub fn ticket(t: &client::Ticket) -> TicketView;                          // kind, priority, status and their words
// draw
pub fn row(v: &RowView, k: &Kit, press: PressHandler) -> El;
```

A body's options (copy button, wrapped tables, links) travel as one `Body` value built in one place, so a new option is a field and not an argument through 19 files.

**Deleted:** `needs::{two_lines, latest_entry, latest_parts}`, the row bodies in `recent`, `search`, `shelf`, `sheet` and `rail`, `home::{name, id_name, press_row, list_row}`, and the second copies of ticket status and card state.

### 4.4 Actions on a post

Search: `grep -rnE 'fn (copy|quote|react|reply|share|forward|mark_|read_(row|one|all|item)|as_written|sheet_row|chips)' app/src/ui`.

| Piece | Where |
|---|---|
| The phone's sheet and swipe, the Mac's chips and menu | post_actions.rs: `At` :34, `Acts` :56, `wrap` :215, swipe :286 to 318, `chips` :476, `react` :680, `reply` :743, `quote_selected` :771, `copy` :868, `layer` :911, `read_item` :968, `sheet_row` :1089, `destinations` :1420, quote, share and forward text :1511 to 1550 |
| A thread's menu | thread/menu.rs: `ThreadMenu` :26, `RowThread` :51, `trigger` :142, `open_row_at` :166, `mark_unread` :242, `mark_read_listed` :267, `layer` :383, `written` :671 |
| Read and unread | channel/unread.rs:47, 339, 456, needs/read_all.rs:53 |
| Others | thread/edit.rs, thread/post_link.rs, thread/bar/moving.rs, image/remove.rs, image/share.rs, code.rs |

**Change that had to touch them:** 867063ab4 (mark unread, 14 modules, #3139), a871df2bc (#2769), d38a0f49d (#3078).

**Owner:** `talk::actions`, over `rules::actions`.

```rust
// rules
pub fn offered(on: &Subject, may: &May) -> Vec<Action>;   // order, words and icon name, once for both devices
// talk
pub fn act(st: &mut State, on: Subject, a: Action, tx: &mut Tx);
pub fn menu(on: Subject, k: &Kit) -> El;                  // the phone's sheet or the Mac's menu
```

**Deleted:** the separate lists in `sheet_row`, `chips` and `thread::menu::layer`, and the three ways to mark read.

### 4.5 Phone and Mac versions of one screen

Search: `grep -rnE 'device\.phone|\.phone\b|is_phone|WIDE' app/src/ui`.
The switch is in 29 files: image 20, thread/view 8, thread/tick 6, post_actions 6, search 4, three each in thread, thread/edit, report/week, recent, mac_box, channel and channel/entry, two or one in 17 more.

| Piece | Where |
|---|---|
| The two message boxes | phone_box.rs (`Focus` :30, `Parts` :40, `area` :71, `view` :90, `menu` :264, `reply` :289, `channel` :311, `hides_bar` :344) and mac_box.rs (`keep_pills` :22, `restore` :37, `Parts` :187, `area` :205, `view` :232, `key` :366, `paste` :469, `layer` :546) |
| What both use | compose.rs, rich.rs, attach.rs (`Target` :30, `chips` :540, `send` :651, `button` :659), model_pick.rs, conversation.rs `box_view` :186 |
| Facts passed around the side | `post_actions::phone()`, `thread::menu::window`, `display_names::set`, `mark::set_retired`, all set by `layout::view` |

**Change that had to touch them:** 319814f3b (model picker on both boxes, #4702), 078ba4cdb.

**Owner:** `talk::composer` for the box; `core::Layout` for the facts.

```rust
pub struct Layout { pub touch: bool, pub wide: bool, pub rail: Rail, pub width: f32 }   // core, worked out once a frame
pub struct Composer { /* target, draft, picks, files, model, send state */ }              // talk
impl Composer { pub fn view(&self, k: &Kit, l: &Layout) -> El; pub fn send(st: &mut State, to: Target, tx: &mut Tx); }
```

The two boxes stay different drawings where the devices differ (the Mac's keys and formatting, the phone's focus), over one model.
A screen asks `Layout` what it needs, such as `touch`, and not which device it is.

**Deleted:** the two `Parts` types, the two draft-saving paths, and the side channels above.

## 5. Target crates

All live in `app/crates/`, in the app's own workspace.
`yard-app` stays the root package.

| Crate | Holds | May use | Why it is a crate |
|---|---|---|---|
| `yard-app-client` | Wire types, reads and writes, the `Passkey` trait, address, time, push key | none of ours; no Rune | 102 of 287 changes touch it; no Rune, so its 168 tests need no window |
| `yard-app-rules` | What to show (4.3, 4.4), `Loaded`, `Route`, text rules | client; no Rune | The compiler then refuses a drawing type in a rule. Apart from `client` so the wire cannot depend on wording |
| `yard-app-device` | Apple calls, pickers, passkey, Keychain, saved settings, pictures on disk, crash reports | client | The only place with Apple dependencies; `draw` needs its pictures and settings, so it cannot sit in `core` |
| `yard-app-draw` | Theme, icons, rows, tables, code, Markdown, pages, page frame, `Fit` | client, rules, device | Used by everything above. Never names `State`: a press handler comes in as an argument |
| `yard-app-core` | `State`, navigation, loading, sign-in, `Layout`, the `Screen` trait | the four above | What every screen shares |
| `yard-app-talk` | Channel, thread, posts, cards, actions, composer, images | core and below | About 160 of 287 changes touch it, 50 touch nothing else |
| `yard-app` | All other screens; `main.rs`, the web entry, the frame (layout, bar, Mac menus, notifications), the list of screens, whole-app tests | all | The package the builds and tools name |

Cargo refuses a cycle between crates, so the "may use" column is the check.

**Dropped, and why:**

- *A crate for the other screens, with a thin app over it.*
  `yard-app` compiles whenever a screen changes, and all of the frame is 2,305 lines, so the split would save nothing for a screen and improve none of the five kinds of change in section 7.
  The layer count (section 8) keeps screens from naming the frame.
  The binary itself is already thin: `main.rs` calls `ui::start`.
- *One crate per screen.*
  98 pairs of screens refer to each other 301 times, and `Route` removes only the openings.
- *One crate for the phone and one for the Mac.*
  Both draw the same screens; the switch is inside a view.
- *Client and wire types apart.*
  Each read's types sit beside its function and change together.
- *A crate for `yard-notify`.*
  It links no Rune today by including two files by path.
  A crate improves none of the five kinds either, and unblocks no step.

## 6. How screens reach shared state

Rune stores a press handler without its type and turns it back into the app's one state type when it runs; a handler written for another type panics.
It has no general way to narrow a handler to part of the state (read in Rune's source at the pinned commit).
Two rules follow:

- `State` must be defined **below** every crate that writes `|st: &mut State|`.
  So it is in `core`, below `talk`.
- `draw` is below `State`, so it takes handlers ready made.

`State` cannot then name a screen's type.
It holds:

```rust
// core
pub trait Screen: Any {
    fn route(&self) -> Route;
    fn draw(&self, cx: &View<'_>) -> El;
    fn every(&self) -> Option<Every> { None }          // which timer reads it again
    fn refresh(&self, st: &mut State, why: Why) {}     // timer, pull, retry, after a write
    fn frame(&self, st: &mut State) {}                 // per-frame work: fades, reveals
    fn covered(&self, st: &mut State) {}               // another page went over it
    fn escape(&self, st: &mut State) -> bool { false } // closes what it has open
}
pub struct Feature { pub open: fn(&mut State, &Route) -> Option<Box<dyn Screen>>, pub frame: fn(&mut State), pub start: fn(&mut State) }
```

- **Registration.**
  At start `yard-app` passes `core` a list of `Feature`s, those of `talk` and its own.
  `poll` runs over the open screens and that list, in list order, in place of 25 names.
  The list's order is today's order in `poll`.
- **Borrowing.**
  A hook needs `&mut State`, which owns the screen.
  `core` takes the screen out of the stack, calls the hook and puts it back, so a hook must not look for its own screen in `State`.
  Step 9 proves this on the thread screen first.
- **A screen's own data.**
  Where code matches `Screen::Thread(t)` now (30 files or more), a caller in the same crate asks `st.screen::<Thread>()`.
  A caller in another crate must not ask; it uses a `Route` or `core::loading`.
- **State only one feature reads.**
  Of about 80 fields, few are shared: `screens` is read by 28 modules, `nav` 25, `width` 14, `prefs` 12, `clock` 12, `device` 11, and most others by three or fewer.
  The rest move into a slot looked up by type, `st.of::<Acts>()`, owned by the feature.
- **`Device`** (ui.rs:226 to 297) mixes facts about the device with state of the open menu or box.
  The facts stay in `core`; the rest goes to its feature's slot.

### References to cut first

| Cut | Now | How | Step |
|---|---|---|---|
| `client` → `platform` | `Passkey` 6 times, `PasskeyError` once | Move the trait and the error into `client`; `platform` implements them | 1 |
| `client` side → Rune | `LocalTime` in `time.rs:3` and `profile.rs:8`; a mention in `client/sessions.rs` to check | A plain local-time value; `device` fills it from Rune | 1 |
| `platform` → `ui` | `open_url`, platform.rs:299 to 310 | Move the function up into `ui` | 1 |
| everything → `home` for names | 66 references | `rules::names` | 5 |
| `core` → `talk`, `screens`, `yard-app` | 166 | Hooks, slots and `Route` | 9, 10 |
| `talk` → `screens` | 96 | About 35 are names (5), others the list of places (8), opening (10) and rows (11) | 5 to 16 |
| `draw` → `State` and screens | 22, such as icons.rs:169 `.on_press(super::back)` | Handlers as arguments; `Fit` moves down | 15 |
| `rules` → `compose::ALL` | 1 | Move the constant down | 5 |
| `screens` → `yard-app` | 22: `bar::CLEAR`, `mac::count`, `notify::{Status, ask}` | `Layout` fields and small `core` functions | 16 |

## 7. Five common kinds of change

"Rebuilt" is production lines compiled again, as a share of 65,198, from the sizes in section 2.
The target shares are **estimates**: the redesigns will change the sizes.

| Kind | Example | Modules today | Rebuilt today | Crates touched at the end | Rebuilt at the end | Steps that improve it |
|---|---|---|---|---|---|---|
| A. Change how a post or a row looks or reads | c1f64492f | 14 | 100% | `rules` for words, or `draw` or `talk` for looks | 89%, 84% or 71% | 5, 11, 12, 17, 19, 21 |
| B. Show a new field of a read | 13 changes touched only client and talk, 25 only client and the other screens | client and at least one | 100% | `client`, `rules`, and one of `talk` or `yard-app` | 100% | 6, 7, 8, 12 |
| C. Add a screen | 0f32fa83a | 11 | 100% | `rules` (its route), `yard-app`, `client` if it has a new read | 89% (100% with a new read) | 6 to 11, 17 |
| D. Add an action on a post | 867063ab4 | 14 | 100% | `rules` for the entry, `talk` for the work | 89% | 13, 17 |
| E. Change the composer, or phone against Mac | 319814f3b | 15 | 100% | `talk` | 71% | 14, 21 |

What this honestly gives:

- The gain is in the "touched" columns, from the redesigns.
  The rebuild gain is small wherever a low crate is touched.
- Replaying the 287 commits of the 14 days that changed production files, with today's code in the new crates, 101 touch one crate, 81 two and 105 three or more.
  By the lowest crate each touches, a change would compile about 80% of what it compiles now.
  One that touches only `yard-app` compiles 40%; one that starts in `client`, all of it.
- A sixth gain is not in the table: a change to `draw` or `rules` alone can run its own tests without compiling `talk` or the other screens.

## 8. Steps

**R** is a redesign and **M** a move.
Each is one ticket, one build session and one PR, and main is green after each.

Rules for all of them:

- An M step changes no behaviour and no kept drawing: `git diff --stat app/screens/` is empty, and the count from `cargo nextest list --workspace` is the same before and after.
- An R step names the behaviour it keeps below.
  Its kept drawings must not change either.
  A redesign that finds a difference between two copies keeps each as it is, as an option, and reports it.
  Making them the same is the owner's choice, in another ticket.
- An R step adds the plain tests for its rules before it deletes the old code.
- `app/tests/layers.rs`, from step 1, assigns each module to its target crate, counts the references pointing the wrong way for each pair, and fails when a count rises.
  Each step lowers the counts it cuts.
  This keeps other app work from adding new ones.

| # | Kind | Step | Improves | After |
|---|---|---|---|---|
| 1 | R | Cut what `client` reaches up to, and add the layer count | unblocks 2 | none |
| 2 | M | `client` becomes a crate, with measurements | unblocks 17 | 1 |
| 3 | M | Split `ui.rs`, `thread.rs`, `home.rs` | unblocks 6 to 10 | none |
| 4 | M | Split the other large files | unblocks 11 to 14 | 3 |
| 5 | R | One owner for names and text rules | A | 3 |
| 6 | R | One way to load, on the simple screens | B, C | 3 |
| 7 | R | The same for System, tickets, sheet and search | B, C | 6 |
| 8 | R | The same for channel, thread, Home, Recent and Needs you | B, C | 7 |
| 9 | R | Screens as trait objects, hooks and slots in place of names | C | 8 |
| 10 | R | One `go(Route)` | C | 9 |
| 11 | R | One row | A, C | 4, 5, 10 |
| 12 | R | One view of a post, a card and a ticket | A, B | 11 |
| 13 | R | One list of actions on a post | D | 12 |
| 14 | R | One composer, and `Layout` | E | 4, 12 |
| 15 | R | Drawing takes handlers and never names `State` | unblocks 19 | 5, 11 |
| 16 | R | Cut what is left pointing the wrong way | unblocks 17 to 21 | 13, 14, 15 |
| 17 | M | `rules` becomes a crate | A, C, D | 2, 16 |
| 18 | M | `device` becomes a crate | unblocks 19 | 17 |
| 19 | M | `draw` becomes a crate | A | 18 |
| 20 | M | `core` becomes a crate | unblocks 21 | 19 |
| 21 | M | `talk` becomes a crate | A, E | 20 |

### What each redesign keeps, and what proves it

| Step | Behaviour kept | Proof |
|---|---|---|
| 1 | Sign-in with a passkey, its refusals, local times | Existing tests of `client` and `platform`, moved with the trait |
| 5 | "You", "Yard", a display name, a capitalised id; stored text never holds a display name; mentions outside code and links only | Tests in `display_names`, `links` and `compose`; a plain table of names |
| 6 to 8 | The 5 s and 10 s timers; an old answer never replaces a new one; a failed read keeps what is shown; a 401 opens sign-in; System's retry and its "not answering since"; joining pages in Recent and a channel | New plain tests of `Loaded`, one for each; `ui_tests/reads.rs` (pull to refresh); each screen's own tests |
| 9 | The order of work in a frame; a closed screen's late answer lands nowhere; Escape closes one thing | A plain test that records the order of hooks; tests in `ended` and `thread` |
| 10 | Where each opening lands at three widths, what Back returns to, a thread staying open across places, the place kept at quit | A plain table for `landing` written from the present tests; the tests of `places` and `ui_tests/home.rs` |
| 11, 12 | Every word, mark, time and order on every row, post, card and ticket | The kept drawings in `app/screens/`; plain tests of `rules` |
| 13 | The actions offered, their order and words on each device; a refused write restores the post | Plain table of `offered`; tests in `post_actions` and `thread/menu` |
| 14 | Drafts saved under their old keys, pills, Return and Shift-Return, paste, files, an unsure send | The kept-settings sample in `app/src/prefs.rs`; tests in both boxes |
| 15, 16 | Everything drawn and pressed | Kept drawings and the control walk in `app/AGENTS.md`, Check a screen |

### Step 2, the first crate

It tests the shakiest assumption, that a crate boundary is worth what it costs, on the crate with the fewest cuts.
It also proves the machinery every later move needs (section 10).

Measure on the same machine, before and after, three runs each, and give the medians: the last four rows of section 1, plus the same rows for one line in `client.rs`.
Use CPU time and peak memory to decide, since wall time on a shared machine is noisy.

- **Go on with the later moves** when a non-incremental test build after a `ui/thread.rs` edit uses at least 5% less CPU or peak memory, and no incremental rebuild is more than 1 s slower.
  `client` is 7% of all lines, so 5% is near the most it can give.
- **Otherwise stop the moves.**
  Keep `client` as a crate if nothing got slower, since it holds Rune out; undo it if something did.
  Steps 3 to 16 go on either way: they are what narrows changes.
  Steps 17 to 21 then wait for a new reason, and the count in `app/tests/layers.rs` keeps the layers.

### App work during the moves

- Steps 1 to 16 pause nothing.
  They work inside the one crate, and git follows a moved file when main is merged into an open branch.
- Step 21 moves the most files (45,268 lines with tests).
  **App merges pause from that PR's last merge of main until it lands, about one CI run** (the app job's limit is 45 minutes).
  Otherwise a file added to the old folder in between would be left where no crate compiles it, and its tests would vanish without a failure.
  Tickets keep building meanwhile.
- Steps 2 and 17 to 20 need no pause.
  They move few files, and the test count above catches a file left behind.

## 9. Large files

Commits are of the 14 days, first parent.
Split once: by step 3 or 4, within the crate, so the later move carries whole files.

| File | Commits | Lines | Splits into | Step |
|---|---|---|---|---|
| `ui.rs` | 93 | 1,200 | `ui/device.rs` (226 to 297), `ui/state.rs` (299 to 735), `ui/poll.rs` (736 to 838), `ui/controls.rs` (`Fit`, `wrapping`, `check`, `when`; 839 to 900), `ui/reading.rs` (`run`, `read`, `part`; 902 to 1032); `start` and the `screens!` list stay | 3 |
| `ui/thread.rs` | 68 | 1,218 | `thread/reads.rs` (544 to 885), `thread/seen.rs` (886 to 1021), `thread/picks.rs` (1022 to 1217); state and opening stay | 3 |
| `ui/home.rs` | 54 | 1,139 | `home/names.rs` (282 to 300), `home/open.rs` (450 to 573), `home/lists.rs` (581 to 840), `home/health.rs` (842 to 930), `home/capsule.rs` (1002 to 1060) | 3 |
| `ui/channel.rs` | 49 | 1,107 | `channel/reads.rs`, `channel/open.rs` | 4 |
| `ui/post_actions.rs` | 33 | 1,555 | `post_actions/swipe.rs`, `sheet.rs`, `destinations.rs`, `words.rs` (quote, share, forward) | 4 |
| `ui/settings.rs` | 19 | 2,196 | `ui/page_frame.rs` (`head`, `column`, `heading`, `note`; 294 to 433), `settings/tests.rs` (from 741) | 4 |
| `ui/search.rs` | 18 | 2,549 | `search/asking.rs` (39 to 622), `search/rows.rs` (622 to 860), `search/tests.rs` (from 1199) | 4 |
| `ui/recent.rs` | 13 | 2,159 | `recent/reads.rs` (184 to 540), `recent/rows.rs` (542 to 779), `recent/tests.rs` (from 833) | 4 |
| `ui/mac_box.rs` | 13 | 1,920 | `mac_box/keys.rs` (22 to 180, 366 to 545), `mac_box/tests.rs` (from 626) | 4 |

- **Recent and Mac box split (t-3314):** Recent reads, rows and tests, and Mac box draft and key handling and tests live in the modules above.
  The move preserves behaviour, kept drawings and the workspace test count, and keeps the existing test paths and filters.
- **Settings and search split (t-3313):** the shared page frame, search reads and rows, and each screen's tests live in the modules above.
  The move preserves behaviour, kept drawings and the workspace test count, and updates filters for moved tests.
- **Channel and post actions split (t-3312):** channel reads and opening, and post swipe, sheet, destinations and words live in the modules above.
  The move preserves behaviour, kept drawings, test names and the workspace test count.
- **`ui/home.rs` split (t-3252):** role names, opening places, lists, health and capsules live in the five Home modules above.
  The move preserves behaviour, kept drawings and the workspace test count, and updates filters for moved tests.
- **`ui/thread.rs` split (t-3251):** reading, seen markers and picks live in the three modules above; thread state and opening remain in `thread.rs`.
  The move preserves behaviour, kept drawings, test names and the workspace test count.
- **`ui.rs` split (t-3250):** device, state, polling, controls and reading live in the five modules above; `start` and the screens list remain in `ui.rs`.
  The move preserves behaviour, kept drawings and the workspace test count, and updates filters for moved tests.
- **The four not checked before collide little**: 13 to 19 commits each, against 93 for `ui.rs`.
  Most of their length is tests.
- **Channel and thread** changed together most, 41 times, then `ui.rs` with `thread` 37 and with `channel` 33.
  Splitting files does not cure that; steps 8 to 13 do.
- `ui/needs.rs` (34 commits) and `ui/ticket.rs` (29) are not split here.
  Steps 8, 11 and 12 take their reads and rows out.

## 10. What depends on the package's shape

**Workspace and test selection.**
With a root package, a plain `cargo test` covers that package only, so tests in a new crate would be skipped without a failure.
Step 2 sets `[workspace] members = ["crates/*"]` and `default-members = [".", "crates/*"]`, and adds `--workspace` in `.github/workflows/app.yml` (build, clippy, nextest), `app/bump-rune.py`, `app/AGENTS.md`, and the app's `host_checks` and `generated` in `yard/yard.example.toml`, with its copy in `yard/deploy/INSTALL.md`.
The deployed config is a separate owner step.
`cargo fmt --check` becomes `cargo fmt --all --check`.

**Test-only code across crates.**
`cfg(test)` is off in a crate built for another crate's tests.
`ui.rs` has 35 such places, `platform/notify` 14, `image` 11, `platform.rs` 9, and others a few.
Each crate gets a `test-support` feature, turned on only from `[dev-dependencies]`.
Code that must differ in tests is `cfg(any(test, feature = "test-support"))`, or better a value passed in.
`ui.rs:839` `local`, which uses UTC in tests, becomes the injected clock.
Step 2 proves this on `client`.

**Where tests live.**

- About 170 tests go with `client`, 38 with `rules`, 85 with `device` and 99 with `draw` (counted from the sizes in section 2).
- `talk` and the other screens have about 1,550 tests that run the app with no window.
  Those of the other screens stay in `yard-app`; about 640 are `talk`'s.
  A crate below `yard-app` cannot start the whole app: a dev-dependency back up would build its types twice, and they would not match.
  So `core`'s `test-support` holds the present helpers (`runtime`, `until`, `compare`) and takes the list of `Feature`s.
  A test that opens only its own crate's screens stays with them; one that crosses goes to `yard-app`.
  How many cross is UNVERIFIED; step 16 counts them and puts the number in step 21's ticket.
- `app/src/prefs.rs`'s sample of old settings reads types of `attach`, `cards` and `compose`, so that test goes up to `yard-app`.

**Fixtures and paths.**
`fixture!`, `app/screens/`, `app/tests/fonts/`, `app/src/fixture_audit.rs`, the source scan in `app/src/prefs.rs`, and `app/tests/design_lines.rs` all build paths from `CARGO_MANIFEST_DIR`, which changes in a sub-crate.
`include_str!`
needs its path when it compiles, so a function that finds `app/` cannot serve `fixture!`.
Step 2 adds a variable that Cargo sets for every crate it builds, in a new `app/.cargo/config.toml`:

```toml
[env]
YARD_APP_DIR = { value = ".", relative = true, force = true }
```

- **Included files, at compile time.**
  `fixture!`
  becomes `include_str!(concat!(env!("YARD_APP_DIR"), "/../yard/console/fixtures/", $path))`.
  The same change goes to the other `include_str!`s that use `CARGO_MANIFEST_DIR`: `ui/mark.rs` (production code), `ui/report/tests/served.rs`, `showcase_tests.rs` and `app/tests/`.
  An include that climbs by `../` (`ui/channel/direct_tests.rs`, `ui/sheet/tests.rs` and others) breaks when its file moves, so the step that moves the file rewrites it as `fixture!`, or with `YARD_APP_DIR` when it is not a console fixture.
- **Files read while a test runs.**
  These use `Path::new(env!("YARD_APP_DIR"))` in place of `CARGO_MANIFEST_DIR`.
  No helper function is needed.
- **The macro.**
  `fixtures.rs` and its `reads` move to `client` with step 2, behind `test-support`.
  Every use of `fixture!`
  today is in them, `client/inbox.rs` or `client/ticket.rs`.
  The first later crate that needs it exports it from `client`; `env!`
  gives the same directory in every crate.
- **Scans.**
  `fixture_audit.rs` and the scan in `prefs.rs` must read `src` and `crates/*/src`.
- **Where Cargo runs.**
  Cargo reads this file only when run from inside `app/`, which `app/AGENTS.md` already requires.
  From elsewhere the build stops with `YARD_APP_DIR` not defined.
  `force` makes the file win over a value already in the environment.
  Both were tried on a scratch workspace of this shape, with a root crate and `crates/client` reading one fixture through the macro.

Kept drawings stay in `app/screens/`.

**Test names.**
A move changes a test's path.
`app/.config/nextest.toml`, `yard/scripts/quarantine/app/` and the build-host checks (`yard/scripts/check-tests.sh`) name tests by path.
Each move updates them in the same PR.
A stale filter in the first two matches nothing and does not fail, so each move greps them for every module it moves.

**CI.**
t-3167 is changing how the app's checks are divided.
Step 2 waits for it to merge if it is open, and uses its division; no step here divides checks.
A division by crate may be worth a look after step 21, by the rule in `crates.md`.

**`page-viewer`.**
The feature stays on `yard-app`, and `ui/page_viewer.rs` with it.
`measure-viewer-mac.sh` adds `-p yard-app`.

**`yard-notify`.**
Stays a binary of `yard-app`, including `push_key.rs` and `platform/keychain.rs` by path, so it still names no Rune.
Steps 2 and 18 change the two paths.
Those files keep using no `crate::` path.
Step 1's layer test also fails when a file `src/bin/notify.rs` includes names `rune` or `crate::`, which any lane can run.

**The Rune pin.**
`app/bump-rune.py` rewrites the pinned commit only in `app/Cargo.toml`.
Step 18, the first crate to need Rune, puts every Rune crate in `[workspace.dependencies]` there, and members write `workspace = true`, so the script still edits one file.
Rune has other features on the web build, and a member cannot turn default features off when the workspace leaves them on; so the workspace entry sets `default-features = false` and each member's target table adds its features.
`app/tests/bump_rune.rs` gets a case with a member crate.

**Optimised dependencies.**
`[profile.dev.package."*"]`
covers only crates outside the workspace, so the new crates build as `yard-app` does now.

**Mac, iPhone and web builds.**
`run-mac.sh`, `run-ios.sh` and `install.py` build the binary by name and read the version from `app/Cargo.toml`; both stay in the root package.
Apple dependencies move to `device` in step 18, which must pass `cargo check --target aarch64-apple-ios` in the platform job.
`build-web.sh` runs `cargo rustc --lib`, which takes one package: it adds `-p yard-app`, and still finds `yard_app.wasm`.
`app.yml` runs the web release build on a pull request only when a listed file changed, such as `app/Cargo.toml` (`release=` in its scope step); the list gains `app/crates/*/Cargo.toml`.

**`app/AGENTS.md`.**
"Adding a screen or a read" is rewritten in steps 2, 9 and 10, in the same PR as the code it describes.

## 11. Risks

- **Hooks and borrowing** (section 6) may not fit the thread screen.
  Step 9 tries it first; if it fails, hooks become functions in `Feature` that take only `&mut State`, and the layers stand.
- **More public items.**
  `pub(crate)` becomes `pub` at a boundary.
  An item made public only for a test goes behind `test-support`.
- **Steps 8, 12 and 21 are the largest.**
  If one will not fit a session, 8 splits by screen, 12 into post, card and ticket, and 21 stays whole.
- **Redesigns collide with app work**, since they edit the busiest files.
  They run one at a time through steps 6 to 10; the table's "After" column says so.
