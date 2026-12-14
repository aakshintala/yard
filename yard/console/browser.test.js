"use strict";
/* Runs the real page in headless Chrome against fixtures, with no dependency. Run by check.sh; skipped, with a
   line saying so, when no Chrome is found (set CHROME to its path). Two things only a browser can show:
   - a post that tries to load things (raw HTML, an image, a script) makes no request, to any origin;
   - at 390px a wide table and a long code line scroll inside the post, a long word outside code wraps inside it, and the
     page does not scroll sideways;
   - a thread, and a Direct page, opens at its newest post and follows new ones, at 390px and at 1280px; scrolled up, a new
     post moves nothing and "New messages" shows and goes to the newest; scrolled up, a row added at the top, the bottom
     row removed, or a row above the screen growing leaves the first row on screen where it was;
   - at 390px a card's detail is closed under "Show the detail", in the fixed-width face, and scrolls inside the post;
   - at 390px and 1280px a long post and a code excerpt, opened, end with "Show less" and have no control above the opened
     text; "Show less" brings the opening control fully into view and focuses it, scrolling only when it is not in view;
   - at 390px and 1280px a thread's bar is one row (Back or the place, a 120-byte title cut to one line, six members'
     marks, ⋯) with no rule or outlined control and a shadow only once scrolled; pressing the title shows the whole title
     until pressed again, Escape or a scroll; the marks name every member; ⋯ opens the thread's actions; a post's bar is hidden under 900px and shows on focus
     from 900px, and a focused post opens its sheet under 900px and its menu from 900px by the menu key and by Shift+F10;
   - a post's actions, with a real pointer, keys and touch: at 1280px the bar on hover and focus, with the tint; a right click
     opens the menu at the pointer, inside the window at each corner; ⋯, the menu key and Shift+F10 open it under ⋯; Quote
     only with a selection; Escape, a click outside and scrolling close it; the arrows, Enter, Q, R and Ctrl+C work it; no
     dialog opens; a post's address opens the thread at the post, marked for 2 seconds; a post or thread not there is handled;
     at 390px a long press opens the same rows as compact rows;
   - at 390px text selected in a post shows Quote below the selection, and at 1280px above it; a selection over two posts
     shows none; Quote writes the text into the box as a quote and focuses it; at 1280px the menu key offers it too;
   - at 2400px and 1280px a thread's header, posts, day lines, event lines, owed question and box share one column, at
     most 1,000px and centred; an event line starts at the posts' text;
   - at 390px and 1280px a question's card draws each option's prose inset under its label, with no For or Against label,
     and the recommendation first on the recommended option; an answered card is one row, and Show unfolds it into Hide;
   - at 1280px and 390px section headings are 13px, weight 600, 14px above and 6px below; a day line is 12px with a hairline
     each side, 14px above and 4px below; a channel entry has 10px above and below, its text 15px and cut at two lines (three
     in a channel 560px wide or more);
   - at 1440px a channel alone fills the window, its entries and box in one centred column of at most 860px; a thread opens
     as a second card 560px wide; each handle drags and takes its keys within its limits, and the widths are kept after a
     reload; Expand shows the thread by itself, centred at 860px, and Collapse thread puts the channel back; ?solo=1
     restores it; Close closes; at 1000px the thread covers the channel; at 390px there are no handles;
   - at 390px and 1280px "All threads" over 45 threads shows 20 rows, then 40 and 45 after two presses of "Show older";
   - at 390px and 1280px the box of a reply, a new thread and Direct holds the text and Send, with no role control or chip;
     typing @ opens the roles above the box, inside the page, and a press on one writes @<name>; in the Direct composer
     and a Direct thread's box it lists the thread's role only, with a line of text under it, and letters of another role
     show the line alone; "Direct" in the left column has no "+";
   - at 390px and 1280px the box of a thread and of Direct grows from two lines to eight and then scrolls, and a post that
     arrives while it has focus is drawn and leaves its text, cursor and selection as they were. */
const http = require("node:http");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const assert = require("node:assert/strict");
// Every program the run starts, kept so the end of the run can check that Chrome was started once (t-685).
const started = [];
const childProcess = require("node:child_process");
for (const fn of ["spawn", "execFile"]) { const real = childProcess[fn]; childProcess[fn] = function (file, ...rest) { started.push(file); return real.call(this, file, ...rest); }; }
const { launchDevtools, openPage, dumpPage } = require("./chrome_dump.js"); // one Chrome for the run (t-685), its launch retried (t-533)

const chrome = [process.env.CHROME, "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome", "/usr/bin/google-chrome", "/usr/bin/chromium", "/usr/bin/chromium-browser"]
  .find(p => p && fs.existsSync(p));
if (!chrome) { console.log("browser.test.js: no Chrome found, skipping"); process.exit(0); }

const { readyFile, parseDevtoolsActivePort } = require("./ready_file.js");

/* The one wait these tests share, in the shape of yard's Rust tests' (src/test_wait.rs): wait for a named condition under
   one generous bound, and fail naming it. YARD_TEST_WAIT_SECS raises the bound on a slow host. A condition that never
   answers (a DevTools call with no reply) reaches the bound too, and fails naming the condition. */
const WAIT_MS = 1000 * (Number(process.env.YARD_TEST_WAIT_SECS) || 120);
const waitFor = async (what, ok, bound = WAIT_MS) => {
  const end = Date.now() + bound;
  const late = () => new assert.AssertionError({ message: `timed out after ${bound / 1000}s waiting for ${what} (raise YARD_TEST_WAIT_SECS on a slow host)` });
  for (;;) {
    let timer;
    const timeout = new Promise((_, reject) => { timer = setTimeout(() => reject(late()), Math.max(0, end - Date.now())); });
    try { if (await Promise.race([ok(), timeout])) return; } finally { clearTimeout(timer); }
    if (Date.now() > end) throw late();
    await new Promise(r => setTimeout(r, 50));
  }
};
/* A harness page runs on Chrome's virtual clock, which a loaded host does not run down, so its bound is virtual time:
   one budget for every page (PAGE_MS, scaled up with YARD_TEST_WAIT_SECS above its two-minute default), and the page's
   waits end MARGIN_MS short of it, counted from the page's start, so a wait that began late still reports its name
   before the page is dumped. The budget is an upper bound: a page is dumped as soon as it writes its result (t-685). */
const PAGE_MS = 30000 * Math.max(1, WAIT_MS / 120000), MARGIN_MS = 5000;
/* The same wait inside a harness page, put in each as ${pageWait}: wait(label, ok, then) calls then once ok() holds,
   or ends the page with an error naming label (through the page's done when it has one). */
const pageWait = `
const pageEnd = Date.now() + ${PAGE_MS - MARGIN_MS};
const wait = (label, ok, then, end = pageEnd) => { let v = false; try { v = ok(); } catch (e) {} if (v) return then();
  if (Date.now() > end) { const msg = "timed out waiting for " + label + (typeof out === "undefined" ? "" : " after " + JSON.stringify(out));
    return typeof done === "function" ? done(msg) : (document.getElementById("result").textContent = JSON.stringify({ error: msg })); }
  setTimeout(() => wait(label, ok, then, end), 50); };`;

/* The one step every harness takes before it measures layout (t-429), written into each harness page and, over the
   DevTools protocol, into the page itself. First the page's faces load: they load with font-display: swap, so until
   they arrive text is drawn in a fallback face and the swap reflows every row after a measure (t-407). Then the page's
   positions hold still: read() gives the same value on every frame for 200 ms, as the page's own corrections and the
   browser's scroll anchoring can land in different frames (t-381, t-426). The span is time, not a count of frames: a
   count of frames is 25 ms at 120 Hz, less than the gap between two moves of a page that is still changing. By default read() is every element's layout
   box (offset*, which a transform such as the activity pulse leaves alone) and every scroll position; a harness that
   changes something on purpose may narrow it. A frame is W's next animation frame, or 100 ms when none comes, as under
   virtual time headless Chrome may run no rendering step. Calls then(), or fail(why). */
function settled(W, then, fail, read) {
  const D = W.document;
  const page = () => { const s = [];
    for (const e of D.querySelectorAll("*")) {
      if (e.scrollTop || e.scrollLeft) s.push(e.scrollTop, e.scrollLeft);
      if (e instanceof W.HTMLElement) s.push(e.offsetLeft, e.offsetTop, e.offsetWidth, e.offsetHeight);
    }
    return s; };
  const frame = cb => { let d = false; const go = () => { if (!d) { d = true; cb(); } }; W.requestAnimationFrame(go); setTimeout(go, 100); };
  const hold = (last, since, start) => frame(() => { let v; try { v = JSON.stringify((read || page)()); } catch (e) { v = "!" + e; }
    const t = Date.now(); if (v !== last) since = t;
    if (v === last && t - since >= 200) return then(); if (t - start > 6000) return fail("never settled: " + v.slice(0, 300)); hold(v, since, start); });
  const F = D.fonts;
  Promise.all([...F].map(x => x.load())).then(() => F.ready).then(() => {
    const not = [...F].filter(x => x.status !== "loaded").map(x => x.family + " " + x.weight);
    return not.length ? fail("a face did not load: " + not.join(", ")) : hold(null, 0, Date.now());
  }, e => fail("a face did not load: " + e));
}

const serve = handler => new Promise(r => { const s = http.createServer(handler); s.listen(0, "127.0.0.1", () => r(s)); });
const wide = "| " + Array.from({ length: 8 }, (_, i) => `column${i}_with_a_long_unbreakable_name`).join(" | ") + " |\n|" + "---|".repeat(8) + "\n| " + Array.from({ length: 8 }, (_, i) => `value${i}_that_does_not_wrap_at_all_here`).join(" | ") + " |";
const longCode = "```\n" + "yard decision record --owner-said D-118-2 --text ".repeat(6) + "\n```";

const harness = `<!doctype html><meta charset="utf-8"><body><iframe id="f" style="width:390px;height:900px;border:0" src="index.html?fixtures=1#needs/topic/10"></iframe>
<pre id="result"></pre><script>
const f = document.getElementById("f");
${pageWait}
${settled}
const look = () => {
  settled(f.contentWindow, measure, e => { document.getElementById("result").textContent = JSON.stringify({ error: e }); });
};
const measure = () => {
  const d = f.contentDocument, thread = d.getElementById("thread");
  const post = d.getElementById("post-99"), card = d.getElementById("post-98");
  const det = card.querySelector("details"), pre = det && det.querySelector("pre.detail");
  const closed = { open: det && det.open, summary: det && det.querySelector("summary").innerText.trim(), shown: pre && pre.checkVisibility(),
    body: card.querySelector(".body") && card.querySelector(".body").getBoundingClientRect().height };
  if (det) det.open = true;
  const de = d.documentElement;
  const over = sel => [...d.querySelectorAll(sel)].map(e => ({ scroll: e.scrollWidth, client: e.clientWidth, right: e.getBoundingClientRect().right, overflowX: getComputedStyle(e).overflowX }));
  document.getElementById("result").textContent = JSON.stringify({
    found: !!post, page: { scroll: de.scrollWidth, client: de.clientWidth }, body: d.body.scrollWidth, thread: { scroll: thread.scrollWidth, client: thread.clientWidth },
    tables: over("#post-99 .md table"), pres: over("#post-99 .md pre"),
    rule: [...post.querySelectorAll(".md p")].filter(e => e.textContent.includes("─".repeat(65))).map(e => ({ scroll: e.scrollWidth, client: e.clientWidth, right: e.getBoundingClientRect().right, post: post.getBoundingClientRect().right, wrap: getComputedStyle(e).overflowWrap })),
    card: { closed, font: pre && getComputedStyle(pre).fontFamily, md: !!(det && det.querySelector(".md")), opened: over("#post-98 pre.detail") },
    qcard: d.querySelectorAll("#thread .qcard input, #thread .qcard textarea").length, qcardText: (d.querySelector("#thread .qcard .cnote") || {}).textContent || "",
    qcardLoaders: d.querySelectorAll("#thread .qcard a, #thread .qcard img, #thread .qcard iframe, #thread .qcard script, #thread .qcard link, #thread .qcard svg").length,
    loaders: d.querySelectorAll("#thread .md img, #thread .md iframe, #thread .md script, #thread .md link, #thread .md object, #thread .md embed, #thread .md svg, #thread .md source, #thread .md video, #thread .md audio").length
  });
};
f.addEventListener("load", () => wait("the wide post and the card", () => f.contentDocument.getElementById("post-99") && f.contentDocument.getElementById("post-98"), look));
</script>`;

/* At 390px "Show more" on a channel's entry is the topmost thing at its centre: the swipe layer under the entry does not cover it. */
const showMoreHarness = `<!doctype html><meta charset="utf-8"><body style="margin:0">
<iframe id="f" style="width:390px;height:900px;border:0" src="index.html?fixtures=1#w/identities"></iframe>
<pre id="result"></pre><script>
${pageWait}
${settled}
const b85 = () => document.getElementById("f").contentDocument.querySelector('.showmore[data-whole="85"]');
const look = () => {
  const f = document.getElementById("f"), d = f.contentDocument, b = b85();
  settled(f.contentWindow, () => measure(d, b), e => { document.getElementById("result").textContent = JSON.stringify({ error: e }); });
};
const measure = (d, b) => {
  b.scrollIntoView({ block: "center" });
  const r = b.getBoundingClientRect(), hit = d.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
  document.getElementById("result").textContent = JSON.stringify({ hit: hit && (hit.closest(".showmore") ? "showmore" : hit.className || hit.tagName), swipe: !!d.querySelector('[data-row="85"] .swipe') });
};
wait("Show more on the entry", b85, look);
</script>`;

/* A channel's entry whose root holds Markdown (t-491), at width w: cut, then whole after Show more, it draws bold, a list,
   a quote and inline code as a post does, no button in an entry holds a block or a link, a press on the text opens the
   thread, and a press on a link in it follows the link. */
const entryHarness = w => `<!doctype html><meta charset="utf-8"><body style="margin:0">
<iframe id="f" style="width:${w}px;height:900px;border:0" src="index.html?fixtures=1#w/identities"></iframe>
<pre id="result"></pre><script>
const f = document.getElementById("f"), out = {};
const D = () => f.contentDocument, W = () => f.contentWindow;
const done = msg => { if (msg) out.error = msg; document.getElementById("result").textContent = JSON.stringify(out); };
window.onerror = m => done("the harness threw: " + m);
${pageWait}
${settled}
const CUT = "Status: **bold** and \`code\`\\n\\n- one\\n- two\\n\\n> quoted\\n\\nSee [General](#general) and **unclosed";
const WHOLE = "Status: **bold** and \`code\`\\n\\n- one\\n- two\\n\\n> quoted\\n\\nSee [General](#general) and the rest.";
const row = () => D().querySelector('.trow.entry[data-row="85"]');
const look = () => {
  const r = row(), x = r.querySelector(".etext"), cs = e => e && W().getComputedStyle(e);
  const b = r.querySelector("blockquote"), code = r.querySelector("code"), li = r.querySelector("li");
  return { strong: !!r.querySelector("strong") && cs(r.querySelector("strong")).fontWeight, li: li && cs(li).display,
    quote: b && cs(b).borderLeftWidth, code: code && /monospace|Menlo/.test(cs(code).fontFamily), link: !!r.querySelector(".etext a"),
    inPage: x.getBoundingClientRect().right <= W().innerWidth, ends: x.textContent.trim().slice(-1), more: (r.querySelector(".showmore") || {}).textContent,
    blocky: [...D().querySelectorAll(".trow.entry button")].filter(e => e.querySelector("p, div, ul, ol, li, blockquote, pre, table, a")).length };
};
const press = e => { const q = e.getBoundingClientRect(), hit = D().elementFromPoint(q.left + 4, q.top + q.height / 2); out.hit = hit && hit.tagName; hit.click(); };
const fail = e => done(e);
wait("the entry", row, () => {
  W().eval(\`Object.assign(chatTopics(data["topics?work=identities&state=any&order=started"]).find(t => t.id === 85), { root_text: \${JSON.stringify(CUT)}, root_more: true }); renderPane()\`);
  settled(W(), () => {
    out.cut = look();
    row().querySelector(".showmore").click();
    wait("the whole root", () => row().querySelector('.showmore[aria-expanded="true"]'), () => {
      W().eval(\`data["topics/85"].posts[0].text = \${JSON.stringify(WHOLE)}; renderPane()\`);
      settled(W(), () => {
        out.whole = look();
        row().scrollIntoView({ block: "center" });
        press(row().querySelector(".etext li"));
        wait("the thread", () => /topic\\/85$/.test(W().location.hash), () => {
          out.opened = W().location.hash;
          W().location.hash = "#w/identities";
          wait("the channel again", () => row() && !/topic/.test(W().location.hash), () => settled(W(), () => {
            row().scrollIntoView({ block: "center" });
            press(row().querySelector(".etext a"));
            wait("the link", () => W().location.hash !== "#w/identities", () => { out.linked = W().location.hash; done(); });
          }, fail));
        });
      }, fail);
    });
  }, fail);
});
</script>`;

/* A wait that begins late in the page's life, 10 s of virtual time in, still ends inside the page's budget and names what it
   waited for. */
const lateHarness = `<!doctype html><meta charset="utf-8"><body><pre id="result"></pre><script>
${pageWait}
setTimeout(() => wait("a thing that never comes", () => false, () => {}), 10000);
</script>`;

/* The activity indicator as Chrome computes it: one thread with a role working, one where roles only hold the post. */
const activityHarness = `<!doctype html><meta charset="utf-8"><body>
<iframe id="a" style="width:390px;height:900px" src="index.html?fixtures=1#w/fiber-cutover/topic/30"></iframe>
<iframe id="b" style="width:390px;height:900px" src="index.html?fixtures=1#w/identities/topic/85"></iframe>
<pre id="result"></pre><script>
${pageWait}
const read = f => {
  const d = f.contentDocument, ind = d && d.querySelector("#activity .ind");
  if (!ind) return null;
  const s = getComputedStyle(ind);
  return { moving: ind.parentElement.classList.contains("moving"), animation: s.animationName, fill: s.backgroundColor, border: s.borderTopColor, borderWidth: s.borderTopWidth };
};
const ab = () => [read(document.getElementById("a")), read(document.getElementById("b"))];
wait("both activity indicators", () => ab().every(Boolean), () => {
  const [a, b] = ab();
  document.getElementById("result").textContent = JSON.stringify({ working: a, holding: b });
});
</script>`;

/* Where the thread stands: the page opens `hash` in an iframe `w` px wide. A post arrives (the fixture `f` grows by one
   through /follow-grow, and the page polls) while the newest post is in view. Then the box is scrolled up until the
   newest post's end sits half its height below the composer, so its top shows and its end does not, and another arrives; "New messages" is pressed. Then the box is
   scrolled to the top, another arrives, and it is pressed again. What the reader sees is measured from the page's boxes,
   not the app's own state: the posts show between the sticky header (or the posts box's top) and the composer. Each step
   waits for what it measures (a post drawn, the scroll applied, the button gone), not for a fixed time; a post drawn, it
   also waits until the scroll and the first post's place are the same on every frame for 200 ms, as the page's own
   correction and the browser's scroll anchoring can land in different frames. */
const followHarness = (w, hash, f) => `<!doctype html><meta charset="utf-8"><body style="margin:0">
<iframe id="f" style="width:${w}px;height:800px;border:0" src="index.html?fixtures=1#${hash}"></iframe>
<pre id="result"></pre><script>
const f = document.getElementById("f"), out = {};
const D = () => f.contentDocument, W = () => f.contentWindow;
const posts = () => D() && D().querySelector("#thread #posts, #thread #chat-posts");
const items = () => posts() ? [...posts().querySelectorAll('[id^="post-"], .trow')] : [];
const newest = () => items()[items().length - 1];
const pos = () => posts().scrollTop + D().scrollingElement.scrollTop;
const shown = () => {
  const p = posts().getBoundingClientRect(), head = D().querySelector("#thread > header"), foot = D().querySelector("#thread .composer, #thread > .archbar");
  return { top: Math.max(p.top, head ? head.getBoundingClientRect().bottom : 0), bottom: Math.min(p.bottom, W().innerHeight, foot ? foot.getBoundingClientRect().top : Infinity) };
};
const inView = e => { const r = e.getBoundingClientRect(), v = shown(); return r.bottom > v.top + 1 && r.top < v.bottom - 1; };
const atNewest = () => { const r = newest().getBoundingClientRect(), v = shown(); return inView(newest()) && r.bottom <= v.bottom + 2; };
const button = () => { const b = D().querySelector("[data-newest]"); if (!b) return { shown: false }; const r = b.getBoundingClientRect();
  return { shown: !b.hidden && r.height > 0, inPage: r.top >= 0 && r.bottom <= W().innerHeight, aboveComposer: r.bottom <= shown().bottom + 1, label: b.textContent }; };
const done = msg => { if (msg) out.error = msg; document.getElementById("result").textContent = JSON.stringify(out); };
window.onerror = m => done("the harness threw: " + m);
window.onunhandledrejection = e => done("the harness threw: " + (e.reason && e.reason.message || e.reason));
${pageWait}
const box = () => { const p = posts(); return getComputedStyle(p).overflowY === "auto" && p.scrollHeight > p.clientHeight ? p : D().scrollingElement; };
const grow = (label, then) => { const n = items().length; fetch("/follow-grow?f=${f}").then(() => { W().refresh(); wait(label, () => items().length > n, then); }); };
${settled}
/* The shared step, on the whole page or on what read() gives. */
const settle = (read, then) => settled(W(), then, done, read);
const scrollTo = (label, top, then) => { box().scrollTop = top; wait(label, () => Math.abs(box().scrollTop - Math.max(0, top)) <= 1, then); };
/* A post arrives while the owner is scrolled up: record whether anything moved and the button, press it, wait until the
   newest post shows and the button is gone. */
const where = () => [pos(), items()[0].getBoundingClientRect().top, items().length];
const behind = (key, then) => settle(where, () => {
  const before = pos(), first = items()[0].getBoundingClientRect().top;
  grow(key + ": the new post", () => settle(where, () => {
    out[key] = { moved: pos() !== before || items()[0].getBoundingClientRect().top !== first, newestInView: inView(newest()), button: button() };
    const b = D().querySelector("[data-newest]"); if (b) b.click();
    wait(key + ": the newest post after pressing", () => atNewest() && !button().shown, () => { out[key].pressed = true; then(); });
  }));
});
/* A Direct page pages by when a thread started: "Load older threads", pressed while scrolled up (or the scroll to the top itself), brings in threads whose newest
   post is newer than any shown. No post arrived, so "New messages" stays hidden. The page is then unloaded: in fixtures
   mode every page of a Direct list is the same file, so a poll's re-read of the older pages would never reach the end.
   The older page is set up before the scroll: the scroll itself asks for the page before, and a click while that is
   loading is ignored, so whichever asks first must get it (t-426). */
const older = () => { const n = items().length; fetch("/follow-older?f=${f}").then(() => scrollTo("the top before Show older", 0, () => {
  const b = D().querySelector("[data-chat-older]");
  if (b) b.click();   // else scrolling to the top has already asked for the page before
  wait("the older threads", () => items().length > n, () => settle(null, () => {
    out.older = { button: button() };
    f.src = "about:blank"; done();
  }));
})); };
wait("the thread at its newest post", () => items().length > 10 && atNewest(), () => {
  settle(null, opened);
});
function opened() {
  out.open = { atNewest: atNewest(), scrolled: pos() > 0, button: button() };
  grow("the post that follows", () => settle(null, () => {
    out.follow = { atNewest: atNewest(), button: button() };
    const r = newest().getBoundingClientRect(), up = Math.round(shown().bottom - r.bottom + r.height / 2);   // its end half its height below the foot
    scrollTo("the newest post's end out of view", box().scrollTop - up, () => settle(null, () => {
      const t = newest().getBoundingClientRect().top, v = shown();
      out.partial0 = { topShows: t >= v.top - 1 && t < v.bottom - 1, endShows: atNewest() };
      behind("partial", () => scrollTo("the top", 0, () => behind("up", () => ${JSON.stringify(f)}.includes("/direct/") ? older() : done())));
    }));
  }));
}
</script>`;
/* A running run (t-225, D-225-1 (3)): the page opens run 14 at `w` px, with no event yet. A big event arrives (/run-grow), so
   the run first outgrows the window with this append; then a small one while the reader is at the end, one while
   scrolled to the top, and one at the end again. Measured from the page's boxes: the box that scrolls is the thread's
   column when it overflows, else the page. */
const runHarness = w => `<!doctype html><meta charset="utf-8"><body style="margin:0">
<iframe id="f" style="width:${w}px;height:800px;border:0" src="index.html?fixtures=1#needs/s/14"></iframe>
<pre id="result"></pre><script>
const f = document.getElementById("f"), out = {};
const D = () => f.contentDocument, W = () => f.contentWindow;
const list = () => D() && D().querySelector("#run-events");
const count = () => list() ? list().querySelectorAll(".ev").length : -1;
const done = msg => { if (msg) out.error = msg; document.getElementById("result").textContent = JSON.stringify(out); };
window.onerror = m => done("the harness threw: " + m);
${pageWait}
${settled}
const box = () => { const t = D().getElementById("thread"); return W().getComputedStyle(t).overflowY === "auto" && t.scrollHeight > t.clientHeight ? t : D().scrollingElement; };
const atEnd = () => { const b = box(); return b.scrollHeight - b.scrollTop - b.clientHeight < 4; };
const settle = then => settled(W(), then, done);
const grow = (label, lines, then) => { const n = count(); fetch("/run-grow?lines=" + lines).then(() => { W().refresh(); wait(label, () => count() > n, () => settle(then)); }); };
const state = () => ({ top: box().scrollTop, end: atEnd(), thread: box() === D().getElementById("thread") });
wait("the run with no event", () => list() && count() === 0 && /No events yet/.test(list().textContent), () => settle(() => {
  const node = list();
  out.start = state();
  grow("the big event", 80, () => {
    out.big = { ...state(), same: list() === node, empty: /No events yet/.test(list().textContent), overflows: box().scrollHeight > box().clientHeight };
    box().scrollTop = 0;
    wait("the top", () => box().scrollTop === 0, () => settle(() => grow("an event while scrolled up", 3, () => {
      out.up = state();
      box().scrollTop = box().scrollHeight;
      wait("the end", atEnd, () => settle(() => grow("an event at the end", 3, () => { out.end = state(); done(); })));
    })));
  });
}));
</script>`;

/* Where the owner reads, scrolled up (t-368): the page opens `hash` `w` px wide and the box is scrolled to the middle. Then,
   one at a time, a row is added at the top, the bottom row is removed, and a row above the screen grows (the fixture `f`
   changes through /anchor-step, and the page polls). The page settles first (its faces loaded, its positions still). After
   each, once the first row on screen and the scroll are the same on every frame for 200 ms, the first row on screen is the
   same row at the same place. */
const anchorHarness = (w, hash, f) => `<!doctype html><meta charset="utf-8"><body style="margin:0">
<iframe id="f" style="width:${w}px;height:800px;border:0" src="index.html?fixtures=1#${hash}"></iframe>
<pre id="result"></pre><script>
const f = document.getElementById("f"), out = {};
const D = () => f.contentDocument, W = () => f.contentWindow;
const posts = () => D() && D().querySelector("#thread #posts, #thread #chat-posts");
const items = () => posts() ? [...posts().querySelectorAll('[id^="post-"], .trow')] : [];
const done = msg => { if (msg) out.error = msg; document.getElementById("result").textContent = JSON.stringify(out); };
window.onerror = m => done("the harness threw: " + m);
window.onunhandledrejection = e => done("the harness threw: " + (e.reason && e.reason.message || e.reason));
${pageWait}
const box = () => { const p = posts(); return getComputedStyle(p).overflowY === "auto" && p.scrollHeight > p.clientHeight ? p : D().scrollingElement; };
const edge = () => { const p = posts().getBoundingClientRect(), head = D().querySelector("#thread > header"); return Math.max(p.top, head ? head.getBoundingClientRect().bottom : 0); };
const first = () => { const t = edge(), all = items(), i = all.findIndex(e => e.getBoundingClientRect().bottom > t + 1);
  return { key: all[i].id || all[i].dataset.row, index: i, at: Math.round(all[i].getBoundingClientRect().top) }; };
const height = i => items()[i].getBoundingClientRect().height;
${settled}
/* The shared step, on the whole page or on what read() gives. */
const settle = (read, then) => settled(W(), then, done, read);
const steps = [["top", n => items().length === n + 1], ["bottom", n => items().length === n - 1], ["grow", (n, h) => height(1) > h + 50]];
const step = i => {
  if (i === steps.length) return done();
  const [name, ok] = steps[i], where = () => [first(), box().scrollTop, items().length];
  settle(where, () => {
    const before = first(), n = items().length, h = height(1);
    fetch("/anchor-step?f=${f}&s=" + name).then(() => { W().refresh(); wait(name, () => ok(n, h), () => settle(where, () => { out[name] = { before, after: first() }; step(i + 1); })); });
  });
};
wait("the posts drawn", () => items().length > 10 && box().scrollTop > 0, () => settle(null, () => {
  const b = box(); b.scrollTop = Math.round(b.scrollHeight / 2 - b.clientHeight / 2);
  wait("the middle", () => Math.abs(b.scrollTop - Math.round(b.scrollHeight / 2 - b.clientHeight / 2)) <= 1, () => step(0));
}));
</script>`;
/* The thread's header and a post's menu at width w (Amendment 2026-12-07 (16)). Thread 10 is served with a 120-byte title. */
const TITLE = "A title of exactly one hundred and twenty bytes, written to be longer than one line of the header at any width of it, ok";
/* The box of a reply, a new thread or Direct, at one width (Amendment 2026-12-07 (17)). */
const boxHarness = (w, hash, role) => `<!doctype html><meta charset="utf-8"><body style="margin:0">
<iframe id="f" style="width:${w}px;height:800px;border:0" src="index.html?fixtures=1#${hash}"></iframe>
<pre id="result"></pre><script>
const f = document.getElementById("f"), out = {};
const D = () => f.contentDocument, W = () => f.contentWindow;
const done = msg => { if (msg) out.error = msg; document.getElementById("result").textContent = JSON.stringify(out); };
${settled}
window.onerror = m => done("the harness threw: " + m);
${pageWait}
const R = e => e.getBoundingClientRect();
wait("the box and the roles", () => D().querySelector("#thread .composer textarea") && D().querySelector("#nav [data-go^='dm/']"), () => settled(W(), () => {
  const form = D().querySelector("#thread .composer"), ta = form.querySelector("textarea");
  out.controls = [...form.querySelectorAll("button, input, select, [role=button]")].filter(e => e.checkVisibility() && R(e).width > 0).map(e => e.textContent.trim());
  out.chips = form.querySelectorAll(".chip, .chips, .pick, [data-menu], [aria-haspopup]").length;
  out.placeholder = ta.placeholder;
  ta.focus(); ta.value += "@"; ta.setSelectionRange(ta.value.length, ta.value.length);
  ta.dispatchEvent(new (W().InputEvent)("input", { data: "@", inputType: "insertText", bubbles: true }));
  // "Direct" in the left column: its heading and its rows, up to the column's foot, hold no "+" (Amendment 2026-12-09 (24)).
  const h = [...D().querySelectorAll("#nav h2")].find(e => e.textContent.trim() === "Direct");
  let direct = "";
  for (let e = h; e && !e.matches(".foot"); e = e.nextElementSibling) direct += e.textContent + (e.getAttribute("aria-label") || "");
  out.direct = { found: !!h, plus: direct.includes("+") };
  const pick = "${role}", note = () => form.querySelector(".picker .note");
  wait("the panel", () => form.querySelector(".picker [data-tag='" + pick + "']"), () => {
    const panel = form.querySelector(".picker"), de = D().documentElement;
    const shown = e => e.checkVisibility() && R(e).width > 0;
    out.panel = { shown: panel.checkVisibility(), above: R(panel).bottom <= R(ta).top + 1, left: R(panel).left, right: R(panel).right, width: de.clientWidth, scroll: de.scrollWidth,
      rows: [...panel.querySelectorAll("[data-tag]")].map(b => b.dataset.tag), copy: [...panel.querySelectorAll("[data-cc]")].map(b => b.textContent.trim()),
      note: note() ? { text: note().textContent, shown: shown(note()), under: R(note()).top >= R(panel.querySelector("[data-tag]")).bottom - 1, control: note().matches("button, a, [tabindex]") || !!note().querySelector("button, a, [tabindex]") } : null };
    // Letters that match only another role: the line alone, and nothing in the panel a pointer or Tab reaches.
    const before = ta.value;
    ta.value += "des"; ta.setSelectionRange(ta.value.length, ta.value.length);
    ta.dispatchEvent(new (W().InputEvent)("input", { data: "s", inputType: "insertText", bubbles: true }));
    const p2 = form.querySelector(".picker");
    out.other = { rows: p2.querySelectorAll("li").length, note: note() ? note().textContent : null, shown: !!note() && shown(note()),
      reach: [...p2.querySelectorAll("button, a, input, [tabindex]")].filter(shown).length };
    ta.value = before; ta.setSelectionRange(ta.value.length, ta.value.length);
    ta.dispatchEvent(new (W().InputEvent)("input", { inputType: "deleteContentBackward", bubbles: true }));
    wait("the roles again", () => form.querySelector(".picker [data-tag='" + pick + "']"), () => {
      form.querySelector(".picker [data-tag='" + pick + "']").click();
      out.after = { text: ta.value, panel: !!form.querySelector(".picker") };
      done();
    });
  });
}, done));
</script>`;

/* Files at one width (ticket 44), in the reply box (a thread's) or the new-thread box: a file, a photo and a pasted image
   attached, each listed with its name and a remove control, one removed, the box filled to ten, and a picked file and a
   pasted image refused as an eleventh. In the reply page, also a post's two images and its file row. The page with
   fixtures lists a file and sends nothing. */
const filesHarness = (w, hash) => `<!doctype html><meta charset="utf-8"><body style="margin:0">
<pre id="result"></pre><script>
const out = {}, reply = ${JSON.stringify(/topic/.test(hash))}, key = reply ? "yard.files.10" : "yard.files.new";
const done = msg => { if (msg) out.error = msg; localStorage.removeItem(key); document.getElementById("result").textContent = JSON.stringify(out); };
${settled}
window.onerror = m => done("the harness threw: " + m);
localStorage.removeItem(key);
const f = document.createElement("iframe");
f.style.cssText = "width:${w}px;height:900px;border:0"; f.src = "index.html?fixtures=1#${hash}";
document.body.prepend(f);
const D = () => f.contentDocument, W = () => f.contentWindow, R = e => e.getBoundingClientRect();
${pageWait}
const rows = () => [...D().querySelectorAll("#thread .composer .cfiles li")];
const row = name => rows().find(li => li.querySelector(".fname").textContent === name);
const seen = li => { const x = li.querySelector(".x"), n = li.querySelector(".fname"), why = li.querySelector(".fwhy"), form = R(D().querySelector("#thread .composer"));
  return { name: n.textContent, shown: n.checkVisibility() && R(n).width > 0, remove: x.getAttribute("aria-label"), inside: R(x).left >= form.left && R(x).right <= form.right + 1 && R(li).right <= form.right + 1,
    why: why ? why.textContent : null, whyShown: why ? why.checkVisibility() && R(why).width > 0 : null }; };
const file = (name, type) => new (W().File)(["bytes"], name, { type });
const pick = (...files) => { const input = D().getElementById("attach-input"), dt = new (W().DataTransfer)();
  files.forEach(x => dt.items.add(x)); input.files = dt.files; input.dispatchEvent(new (W().Event)("change", { bubbles: true })); };
const paste = name => { const clip = new (W().DataTransfer)(); clip.items.add(file(name, "image/png"));
  const e = new (W().ClipboardEvent)("paste", { clipboardData: clip, bubbles: true, cancelable: true });
  D().getElementById("reply-text").dispatchEvent(e); return e.defaultPrevented; };
const LONG = "a-screenshot-with-a-name-far-too-long-for-one-line-of-the-box-at-any-width.txt";
wait("the page", () => D().getElementById("attach-input") && (!reply || D().querySelectorAll("#post-12 .files .img").length === 2), () => settled(W(), () => {
  if (reply) {
    const post = D().querySelector("#post-12"), text = R(post.querySelector(".text"));
    // A box whose image never loads keeps the space its width and height reserve.
    const ghost = post.querySelector(".files .img").cloneNode(true);
    ghost.querySelector("img").src = ghost.href = "about:blank#never";
    post.querySelector(".imgs").appendChild(ghost);
    out.images = [...post.querySelectorAll(".files .img")].map(a => { const r = R(a), i = a.querySelector("img");
      return { w: r.width, h: r.height, ratio: +a.style.getPropertyValue("--w") / +a.style.getPropertyValue("--h"), left: r.left, right: r.right, textLeft: text.left, postRight: R(post).right,
        lazy: i.loading, full: a.getAttribute("href") === i.getAttribute("src"), tab: a.target }; });
    ghost.remove();
    const row4 = post.querySelector("a.file");
    out.row = { href: row4.getAttribute("href"), tab: row4.target, text: row4.textContent, right: R(row4).right, width: D().documentElement.clientWidth };
  }
  // A file, a photo and a pasted image.
  pick(file(LONG, "text/plain"));
  wait("the file", () => row(LONG), () => {
    pick(file("photo.jpg", "image/jpeg"));
    wait("the photo", () => row("photo.jpg"), () => {
      out.pastePrevented = paste("pasted.png");
      wait("the pasted image", () => row("pasted.png"), () => {
        out.attached = rows().map(seen);
        row("photo.jpg").querySelector(".x").click();
        wait("the photo removed", () => !row("photo.jpg"), () => {
          out.afterRemove = rows().map(li => li.querySelector(".fname").textContent);
          pick(...Array.from({ length: 8 }, (_, i) => file("f" + i + ".txt", "text/plain")));
          wait("ten files", () => rows().length === 10, () => {
            // An eleventh, picked and pasted: each refused with the reason.
            pick(file("notes.txt", "text/plain"));
            wait("the picked file", () => row("notes.txt"), () => {
              out.pastePrevented2 = paste("pasted2.png");
              wait("the pasted image", () => row("pasted2.png"), () => {
                out.refused = [seen(row("notes.txt")), seen(row("pasted2.png"))];
                out.left = rows().length;
                out.page = { scroll: D().documentElement.scrollWidth, client: D().documentElement.clientWidth };
                done();
              });
            });
          });
        });
      });
    });
  });
}, done));
</script>`;

/* The left column at 1280px (t-279), as Chrome draws it: the rows' visible order, that Inbox and System open, the weights of
   names and the colours of the column. The scheme is the device's, set by the flags the test passes. */
const navHarness = `<!doctype html><meta charset="utf-8"><body style="margin:0">
<iframe id="f" style="width:1280px;height:900px;border:0" src="index.html?fixtures=1#w/eval"></iframe>
<pre id="result"></pre><script>
const f = document.getElementById("f"), out = {};
const D = () => f.contentDocument;
const done = msg => { if (msg) out.error = msg; document.getElementById("result").textContent = JSON.stringify(out); };
${settled}
window.onerror = m => done("the harness threw: " + m);
${pageWait}
const hash = () => f.contentWindow.location.hash;
wait("the column", () => D().querySelector('#nav [data-go="system"]') && D().querySelector('#nav [data-go="dm/coordinator"]'), () => { f.contentWindow.eval('Object.assign(data.nav.direct[0], { reading: true, activity: "working" }); renderNav()');   // the fixtures run no session
 settled(f.contentWindow, () => {
  const d = D(), nav = d.querySelector("#nav"), cs = e => f.contentWindow.getComputedStyle(e), box = nav.getBoundingClientRect();
  out.rows = [...nav.querySelectorAll("h2, button")].map(e => { const r = e.getBoundingClientRect();
    return { key: e.dataset.go || e.textContent.trim(), top: r.top, height: r.height, shown: r.height > 0 && r.top >= box.top && r.bottom <= box.bottom + 1 && cs(e).visibility === "visible" && r.left >= box.left && r.right <= box.right + 1 }; });
  const name = go => nav.querySelector('[data-go="' + go + '"]');
  out.weight = { coordinator: cs(name("dm/coordinator")).fontWeight, flywheel: cs(name("dm/flywheel")).fontWeight, eval: cs(name("w/eval")).fontWeight, fiber: cs(name("w/fiber-cutover")).fontWeight };
  out.ink = cs(name("dm/flywheel")).color; out.quiet = cs(nav.querySelector("h2")).color;
  out.base = cs(d.body).backgroundColor; out.scheme = f.contentWindow.matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
  out.live = cs(nav.querySelector(".dot.live")).boxShadow; out.ind = cs(nav.querySelector(".activity .ind")).backgroundColor;
  name("inbox").click();
  const cur = go => name(go).getAttribute("aria-current") === "true";
  wait("Inbox", () => hash() === "#inbox" && cur("inbox"), () => {
    out.inboxCurrent = true;
    name("system").click();
    wait("System", () => hash() === "#system" && cur("system"), () => { out.system = true; done(); });
  });
}, done); });
</script>`;

/* The thread's column at one width (Amendment 2026-12-07 (18)): the edges of the header's title and controls, a post, a
   day line, an event line, the owed question's card and the box, against the pane's. */
const columnHarness = w => `<!doctype html><meta charset="utf-8"><body style="margin:0">
<iframe id="f" style="width:${w}px;height:900px;border:0" src="index.html?fixtures=1#needs/topic/10"></iframe>
<pre id="result"></pre><script>
const f = document.getElementById("f"), out = {};
const D = () => f.contentDocument;
const done = msg => { if (msg) out.error = msg; document.getElementById("result").textContent = JSON.stringify(out); };
${settled}
window.onerror = m => done("the harness threw: " + m);
${pageWait}
const edges = e => { const r = e.getBoundingClientRect(); return { left: r.left, right: r.right }; };
wait("the thread", () => D().querySelector("#posts .question.owed") && D().querySelector("#posts > .event") && D().querySelector("#thread .composer .row"), () => settled(f.contentWindow, () => {
  const d = D(), q = s => d.querySelector(s), post = q("#posts > .post:not(:has(.question))");
  // A 15px classic scrollbar, as on Linux, whatever the platform draws; the pane is re-measured as the page does on a resize.
  const st = d.createElement("style"); st.textContent = "::-webkit-scrollbar { width: 15px; height: 15px }"; d.head.appendChild(st);
  f.contentWindow.dispatchEvent(new Event("resize"));
  out.pane = edges(q("#thread"));
  out.header = { left: edges(q("#thread > header.one > div")).left, right: edges(q("#thread > header.one [data-closethread]")).right };   // the bar's last control, Close
  out.post = edges(post);
  out.text = edges(post.querySelector(".who"));
  out.day = edges(q("#posts > .day"));
  out.event = edges(q("#posts > .event"));
  out.eventAlign = getComputedStyle(q("#posts > .event")).textAlign;
  out.question = edges(q("#posts .question.owed"));
  out.box = edges(q("#thread .composer .row"));
  // The posts grow past the screen with no resize and no call to fitBox, as when a post's detail is opened: the column holds.
  f.style.height = "4000px"; f.contentWindow.dispatchEvent(new Event("resize"));
  out.noScroll = q("#posts").scrollHeight <= q("#posts").clientHeight;
  const spacer = d.createElement("div"); spacer.style.height = "6000px"; q("#posts").appendChild(spacer);
  out.scrolls = q("#posts").scrollHeight > q("#posts").clientHeight;
  out.grown = { post: edges(post), day: edges(q("#posts > .day")), event: edges(q("#posts > .event")), question: edges(q("#posts .question.owed")), header: out.header, box: edges(q("#thread .composer .row")) };
  done();
}, done));
</script>`;

/* The confirm card (console-api.md Amendment (8), ticket 34) on System at 390px: its parts in order, each inside the page,
   the two buttons with their size, whether the page scrolls sideways, and whether Confirm opens its sheet. */
const confirmHarness = `<!doctype html><meta charset="utf-8"><body style="margin:0">
<iframe id="f" style="width:390px;height:900px;border:0" src="index.html?fixtures=1#system"></iframe>
<pre id="result"></pre><script>
const f = document.getElementById("f"), out = {};
const D = () => f.contentDocument;
const done = msg => { if (msg) out.error = msg; document.getElementById("result").textContent = JSON.stringify(out); };
${settled}
window.onerror = m => done("the harness threw: " + m);
${pageWait}
wait("the confirm card", () => D().querySelector("li.confirm .linkrow button"), () => settled(f.contentWindow, () => {
  const d = D(), card = d.querySelector("li.confirm"), r = card.getBoundingClientRect();
  out.card = { left: r.left, right: r.right };
  out.parts = [...card.children].map(e => e.className || e.tagName.toLowerCase());
  out.facts = [...card.querySelectorAll("dt")].map(e => e.textContent);
  out.buttons = [...card.querySelectorAll(".linkrow button")].map(b => { const x = b.getBoundingClientRect(); return { label: b.textContent, h: x.height, left: x.left, right: x.right }; });
  out.edge = getComputedStyle(card).boxShadow;
  out.page = { scroll: d.documentElement.scrollWidth, client: d.documentElement.clientWidth };
  const sheet = d.getElementById("sheet");
  // Each button is hit where its centre is on the phone, so a button another element covers does not count.
  const press = sel => { const b = card.querySelector(sel); b.scrollIntoView({ block: "center" }); const x = b.getBoundingClientRect(), hit = d.elementFromPoint(x.left + x.width / 2, x.top + x.height / 2);
    const covered = !(hit === b || b.contains(hit)); b.click(); return { covered, open: sheet.open, body: d.getElementById("sheet-body").textContent, ok: d.querySelector("#sheet [data-sheet=ok]") ? d.querySelector("#sheet [data-sheet=ok]").textContent : null }; };
  out.confirm = press("[data-confirm-answer]");
  sheet.close();
  out.retract = press("[data-retract]");
  out.retractAction = (card.querySelector("[data-retract]") || {}).dataset && card.querySelector("[data-retract]").dataset.retract;
  done();
}, done));
</script>`;

/* Settings (console-api.md Amendment 13, ticket 47) at width w: #settings opens it with the five groups and the foot, each
   inside the page; the gear that is drawn is at the top of home under 900px and at the foot of the left column from 900px;
   a row opens its screen; a stopping control opens its sheet. */
const settingsHarness = w => `<!doctype html><meta charset="utf-8"><body style="margin:0">
<iframe id="f" style="width:${w}px;height:900px;border:0" src="index.html?fixtures=1#settings"></iframe>
<pre id="result"></pre><script>
const f = document.getElementById("f"), out = {};
const D = () => f.contentDocument, W = () => f.contentWindow;
const done = msg => { if (msg) out.error = msg; document.getElementById("result").textContent = JSON.stringify(out); };
${settled}
window.onerror = m => done("the harness threw: " + m);
${pageWait}
const shown = e => !!e && e.checkVisibility() && e.getBoundingClientRect().width > 0;
wait("Settings", () => D().querySelector("#thread .sfoot") && D().querySelector(".work .gear"), () => settled(W(), () => {
  const d = D(), r = e => e.getBoundingClientRect();
  out.groups = [...d.querySelectorAll("#thread .sgroup h3")].map(h => h.textContent);
  out.inPage = [...d.querySelectorAll("#thread .sgroup, #thread .sfoot")].every(e => r(e).left >= 0 && r(e).right <= ${w} + 0.5);
  out.footLast = d.querySelector("#thread .screen").lastElementChild.className;
  out.page = { scroll: d.documentElement.scrollWidth, client: d.documentElement.clientWidth };
  const gears = [...d.querySelectorAll(".work .gear")].filter(shown);
  out.gears = gears.map(g => g.className);
  const nav = r(d.querySelector(".work")), g = gears[0] && r(gears[0]);
  out.gearAt = g ? { top: Math.round(g.top - nav.top), bottomGap: Math.round(nav.bottom - g.bottom), left: Math.round(g.left - nav.left) } : null;
  out.rowH = Math.min(...[...d.querySelectorAll("#thread .srow")].filter(shown).map(e => r(e).height));
  // A row opens its screen.
  d.querySelector('#thread a[href="#settings/models"]').click();
  wait("the Models screen", () => (d.querySelector("#thread h2") || {}).textContent === "Models", () => {
    out.models = { back: !!d.querySelector('#thread a.back[href="#settings"]'), rows: d.querySelectorAll("#thread [data-setting]").length };
    d.querySelector('#thread a.back').click();
    wait("Settings again", () => d.querySelector('#thread [data-action="restart-workers"]'), () => {
      d.querySelector('#thread [data-action="restart-workers"]').click();
      wait("the sheet", () => d.getElementById("sheet").open, () => {
        out.sheet = d.getElementById("sheet-body").textContent.includes("Restart yardd's workers");
        out.red = [...d.querySelectorAll("#thread .srow.danger")].map(e => e.dataset.action);
        done();
      });
    });
  });
}, done));
</script>`;

/* Spacing (console-api.md Amendment 2026-12-07 (20)) at width w on page `hash`: each section heading shown in the left
   column and the list (its size, weight, and the space between it and what comes before and after), each day line
   (size, the hairline each side, the space before and after), and each channel entry (the space above its first line
   and below its last, the size of its text, the lines it is cut at, and whether a long one is cut). */
const spacingHarness = (w, hash) => `<!doctype html><meta charset="utf-8"><body style="margin:0">
<iframe id="f" style="width:${w}px;height:900px;border:0" src="index.html?fixtures=1#${hash}"></iframe>
<pre id="result"></pre><script>
const f = document.getElementById("f"), out = {};
const D = () => f.contentDocument, W = () => f.contentWindow;
const done = msg => { if (msg) out.error = msg; document.getElementById("result").textContent = JSON.stringify(out); };
${settled}
window.onerror = m => done("the harness threw: " + m);
${pageWait}
const shown = e => e && e.checkVisibility();
const box = e => e.getBoundingClientRect();
const prevShown = e => { for (let p = e.previousElementSibling; p; p = p.previousElementSibling) if (shown(p)) return p; return null; };
const nextShown = e => { for (let n = e.nextElementSibling; n; n = n.nextElementSibling) if (shown(n)) return n; return null; };
wait("the page", () => D().querySelector("#list .t, #posts > .day, #thread #chat-posts .ew") && (${w} < 900 || D().querySelector(".work h2")), () => settled(W(), () => {
  const d = D(), cs = (e, pseudo) => W().getComputedStyle(e, pseudo);
  const heading = (h, around) => { const c = cs(h), p = prevShown(around), n = nextShown(around);
    return { text: h.textContent, size: c.fontSize, weight: c.fontWeight, color: c.color,
      above: p ? Math.round((box(h).top - box(p).bottom) * 10) / 10 : null, below: n ? Math.round((box(n).top - box(h).bottom) * 10) / 10 : null }; };
  out.quiet = cs(d.documentElement).getPropertyValue("--quiet").trim();
  const probe = d.createElement("span"); probe.style.color = "var(--quiet)"; d.body.appendChild(probe); out.quietColor = cs(probe).color; probe.remove();
  out.left = [...d.querySelectorAll(".work h2")].filter(shown).map(h => heading(h, h));
  out.list = [...d.querySelectorAll("#list header.sub")].filter(shown).map(hd => heading(hd.querySelector("h2"), hd));
  out.days = [...d.querySelectorAll("#posts > .day")].filter(shown).map(e => { const c = cs(e), b = cs(e, "::before"), a = cs(e, "::after"), p = prevShown(e), n = nextShown(e);
    return { size: c.fontSize, before: { line: b.borderTopWidth, style: b.borderTopStyle, w: parseFloat(b.width) }, after: { line: a.borderTopWidth, style: a.borderTopStyle, w: parseFloat(a.width) },
      above: p ? Math.round((box(e).top - box(p).bottom) * 10) / 10 : null, below: n ? Math.round((box(n).top - box(e).bottom) * 10) / 10 : null }; });
  const lineCut = (last, lc) => { const h = box(last).height; last.style.webkitLineClamp = "unset"; const full = box(last).height; last.style.webkitLineClamp = ""; return { lines: Math.round(h / parseFloat(lc.lineHeight) * 10) / 10, cut: full > h + 1 }; };
  out.entries = [...d.querySelectorAll("#list .t:not(.e)")].filter(shown).map(t => { const kids = [...t.children].filter(k => shown(k) && k.tagName !== "TIME"), last = t.querySelector(".root"), lc = cs(last), mk = t.querySelector(":scope > .mark");
    return { above: Math.round((Math.min(...kids.map(k => box(k).top)) - box(t).top - parseFloat(cs(t).borderTopWidth)) * 10) / 10,
      below: Math.round((box(t).bottom - Math.max(...kids.map(k => box(k).bottom))) * 10) / 10,
      mark: mk ? [box(mk).width, box(mk).height] : null, size: lc.fontSize, clamp: lc.webkitLineClamp, ...lineCut(last, lc) }; });
  // A channel's chat entries, beside an open thread and on the channel on its own: the starter's mark, the root's text.
  out.chat = [...d.querySelectorAll("#list .ew, #thread #chat-posts .ew")].filter(shown).map(ew => { const kids = [...ew.children].filter(shown), tx = ew.querySelector(".etext"), lc = cs(tx), mk = ew.querySelector(":scope > .mark"), eb = ew.querySelector(".eb"), inner = [...eb.children].filter(shown), pad = cs(ew);
    const first = Math.min(...kids.map(k => box(k).top)), end = Math.max(...kids.map(k => k === eb ? Math.max(...inner.map(c => box(c).bottom)) : box(k).bottom));
    const r = { above: Math.round((first - box(ew).top) * 10) / 10, below: Math.round((box(ew).bottom - end) * 10) / 10, padding: [pad.paddingTop, pad.paddingBottom],
      mark: mk ? [box(mk).width, box(mk).height] : null, text: tx.textContent.trim().length, textShown: !!shown(tx) && box(tx).height > 0 && box(tx).width > 0, markShown: !!mk && !!shown(mk), size: lc.fontSize, clamp: lc.webkitLineClamp, owed: !!ew.querySelector(".t.ask"), ...lineCut(tx, lc) };
    const hold = tx.innerHTML; tx.innerHTML = "<p>" + "a long root line that goes on and on. ".repeat(80) + "</p>"; r.long = lineCut(tx, lc); tx.innerHTML = hold; return r; });
  out.listWidth = box(d.getElementById("list")).width;
  const ps = d.getElementById("posts");
  if (ps) { const mk = (cls, html) => { const e = d.createElement("div"); e.className = cls; e.innerHTML = html; ps.appendChild(e); return e; };
    const ev = mk("event", "an event"), d1 = mk("day", "Tomorrow"), c = mk("post cont", "<div></div><div>a post right after midnight</div>"), p2 = mk("post", "<div></div><div>last</div>"), d2 = mk("day", "Next day");
    out.synth = { eventToDay: Math.round((box(d1).top - box(ev).bottom) * 10) / 10, dayToCont: Math.round((box(c).top - box(d1).bottom) * 10) / 10, postToDay: Math.round((box(d2).top - box(p2).bottom) * 10) / 10 }; }
  done();
}, done));
</script>`;

/* The thread beside its channel (console-api.md Amendment 2026-12-07 (20), as changed by Amendment 2026-12-09 (23)) at width
   w. The channel alone: where its entries and its box stand. A thread opened: each card's box, and the handles. Each
   handle dragged with a real pointer and moved with its keys; a reload with the widths kept; Expand, then Collapse thread;
   ?solo=1 after a reload; Close. Each step's boxes are read once the page holds still. The widths are cleared at the start
   and the end, as one browser profile runs every harness. */
const cardsHarness = w => `<!doctype html><meta charset="utf-8"><body style="margin:0">
<iframe id="f" style="width:${w}px;height:900px;border:0"></iframe>
<pre id="result"></pre><script>
const f = document.getElementById("f"), out = {};
const D = () => f.contentDocument, W = () => f.contentWindow;
const clear = () => { localStorage.removeItem("yard.width.nav"); localStorage.removeItem("yard.width.thread"); };
const done = msg => { if (msg) out.error = msg; clear(); document.getElementById("result").textContent = JSON.stringify(out); };
${settled}
window.onerror = m => done("the harness threw: " + m);
${pageWait}
const shown = e => !!e && e.checkVisibility() && e.getBoundingClientRect().width > 0;
const R = e => { const r = e.getBoundingClientRect(); return { left: Math.round(r.left), right: Math.round(r.right), width: Math.round(r.width) }; };
const boxes = () => { const d = D(), sep = h => ({ shown: shown(h), role: h.getAttribute("role"), now: Number(h.getAttribute("aria-valuenow")), min: Number(h.getAttribute("aria-valuemin")), max: Number(h.getAttribute("aria-valuemax")), cursor: getComputedStyle(h).cursor, width: Math.round(h.getBoundingClientRect().width) });
  return { nav: R(d.getElementById("nav")), list: shown(d.getElementById("list")) ? R(d.getElementById("list")) : null, thread: R(d.getElementById("thread")),
    hNav: sep(d.getElementById("h-nav")), hThread: sep(d.getElementById("h-thread")), layout: d.getElementById("app").dataset.layout, hash: W().location.hash,
    solo: (d.querySelector("#thread [data-solo]") || {}).ariaLabel || null, close: (d.querySelector("#thread [data-closethread]") || {}).ariaLabel || null,
    soloShown: shown(d.querySelector("#thread [data-solo]")), closeShown: shown(d.querySelector("#thread [data-closethread]")),
    current: !!d.querySelector('#list [data-open="topic"][data-id="10"][aria-current="true"]') }; };
let loads = 0;   // each load its own address: a change of the hash alone would not load the page again
const go = (hash, ready, then) => { f.onload = () => wait(hash, ready, () => settled(W(), then, done)); f.src = "index.html?fixtures=1&load=" + (++loads) + "#" + hash; };
const later = then => settled(W(), then, done);
const drag = (h, toX) => { const r = h.getBoundingClientRect(), y = r.top + 100, x = r.left + r.width / 2, P = W().PointerEvent;
  h.dispatchEvent(new P("pointerdown", { bubbles: true, pointerId: 7, button: 0, buttons: 1, clientX: x, clientY: y, isPrimary: true }));
  h.dispatchEvent(new P("pointermove", { bubbles: true, pointerId: 7, buttons: 1, clientX: toX, clientY: y, isPrimary: true }));
  h.dispatchEvent(new P("pointerup", { bubbles: true, pointerId: 7, button: 0, clientX: toX, clientY: y, isPrimary: true })); };
const press = (h, key) => { h.focus(); h.dispatchEvent(new (W().KeyboardEvent)("keydown", { key, bubbles: true, cancelable: true })); };
const posts = () => D().querySelector("#thread #posts .post");
clear();
go("w/identities", () => D().querySelector("#thread #chat-posts .ew"), () => {
  const d = D(), ew = [...d.querySelectorAll("#thread #chat-posts .ew")].map(R), box = d.querySelector("#thread > .composer");
  const inner = e => { const r = R(e), c = getComputedStyle(e); return { left: Math.round(r.left + parseFloat(c.paddingLeft)), right: Math.round(r.right - parseFloat(c.paddingRight)) }; };
  out.alone = { ...boxes(), entries: ew, box: box ? inner(box) : null };
  go("w/identities/topic/10", posts, () => {
    out.open = boxes();
    if (${w} < 900) return done();
    if (${w} < 1100) return done();
    const d = D(), ht = d.getElementById("h-thread"), hn = d.getElementById("h-nav");
    drag(ht, R(ht).left + 4 - 200); later(() => { out.dragWider = boxes();
    drag(ht, ${w} - 100); later(() => { out.dragNarrow = boxes();
    drag(ht, 10); later(() => { out.dragWidest = boxes();
    drag(hn, 400); later(() => { out.dragNav = boxes();
    press(hn, "Home"); press(ht, "Home"); press(ht, "ArrowLeft"); press(ht, "ArrowLeft"); later(() => { out.keys = boxes();
    press(hn, "End"); press(hn, "ArrowRight"); later(() => { out.navEnd = boxes();
    press(hn, "ArrowLeft"); later(() => {
    go("w/identities/topic/10", posts, () => { out.reloaded = boxes();
    D().querySelector("#thread [data-solo]").click(); later(() => {
      const hd = D().querySelector("#thread > header.one"), p = parseFloat(getComputedStyle(hd).paddingLeft), q = parseFloat(getComputedStyle(hd).paddingRight);
      out.solo = { ...boxes(), column: Math.round(R(hd).width - p - q), padLeft: Math.round(p), padRight: Math.round(q), focused: D().activeElement && D().activeElement.ariaLabel };
      D().querySelector("#thread [data-solo]").click(); later(() => { out.collapsed = boxes();
      D().querySelector("#thread [data-solo]").click(); later(() => {
      go("w/identities/topic/10?solo=1", posts, () => { out.soloReload = boxes();
        D().querySelector("#thread [data-closethread]").click(); later(() => { out.closed = boxes();
          [...D().querySelectorAll("#thread #chat-posts .ew .t.e")].at(-1).click(); later(() => { out.another = boxes(); done(); });
        });
      });
      }); });
    }); });
    }); }); }); }); }); }); });
  });
});
</script>`;

/* A question's card (console-api.md Amendment 2026-12-07 (20)) at width w on thread `hash`. A folded card is measured as
   a row, then Show is pressed. The open card's options are read: the key's left edge, the prose's left edge, the number of
   prose paragraphs, where the recommendation sits and how it starts. Also any For or Against label, and whether the card
   or the page is wider than its box. */
const questionHarness = (w, hash) => `<!doctype html><meta charset="utf-8"><body style="margin:0">
<iframe id="f" style="width:${w}px;height:900px;border:0" src="index.html?fixtures=1#${hash}"></iframe>
<pre id="result"></pre><script>
const f = document.getElementById("f"), out = {};
const D = () => f.contentDocument;
const done = msg => { if (msg) out.error = msg; document.getElementById("result").textContent = JSON.stringify(out); };
${settled}
window.onerror = m => done("the harness threw: " + m);
${pageWait}
const edgeOf = card => {
  const d = D(), probe = d.createElement("i"); probe.style.color = "var(--lamp)"; d.body.appendChild(probe);
  const lamp = getComputedStyle(probe).color; probe.remove();
  const cs = getComputedStyle(card);
  return { lamp, shadow: cs.boxShadow, border: cs.borderLeftColor, owed: card.classList.contains("owed") };
};
const open = () => {
  const d = D(), card = d.querySelector("#posts .question:not(.folded)"), cr = card.getBoundingClientRect();
  out.openEdge = edgeOf(card);
  out.options = [...card.querySelectorAll(".opt")].map(o => ({
    key: o.querySelector(".k").textContent,
    keyLeft: o.querySelector(".k").getBoundingClientRect().left,
    labelLeft: o.querySelector(".oh b").getBoundingClientRect().left,
    bodyLeft: o.querySelector(".ob").getBoundingClientRect().left + parseFloat(getComputedStyle(o.querySelector(".ob")).paddingLeft),
    paras: [...o.querySelectorAll(".ob > :not(.rec)")].map(x => x.querySelectorAll("p").length || 1).reduce((a, b) => a + b, 0),
    rec: o.querySelector(".ob > .rec") ? o.querySelector(".ob > .rec").textContent.trim() : null,
    recFirst: !!o.querySelector(".ob > .rec:first-child"),
  }));
  out.labels = /(^|\\n)\\s*(For|Against)\\s*:?\\s*(\\n|$)|\\b(For|Against):/.test(card.innerText);
  out.wider = [...card.querySelectorAll("*")].some(e => e.getBoundingClientRect().right > cr.right + 1);
  out.pageScroll = d.documentElement.scrollWidth <= d.documentElement.clientWidth && d.querySelector("#posts").scrollWidth <= d.querySelector("#posts").clientWidth;
  done();
};
wait("the card", () => D().querySelector("#posts .question"), () => settled(f.contentWindow, () => {
  const d = D(), folded = d.querySelector("#posts .question.folded");
  if (!folded) return open();
  const row = folded.querySelector(".qrow"), line = parseFloat(getComputedStyle(folded.querySelector(".head")).lineHeight);
  out.folded = { height: row.getBoundingClientRect().height, line, chip: (folded.querySelector(".qchip") || {}).textContent || null,
    show: folded.querySelector(".qshow").textContent, opts: folded.querySelectorAll(".opt").length };
  out.foldedEdge = edgeOf(folded);
  folded.querySelector(".qshow").click();
  wait("the unfolded card", () => D().querySelector("#posts .question:not(.folded) .opt"), () => settled(f.contentWindow, () => {
    out.hide = D().querySelector("#posts .question .qshow").textContent;
    open();
  }, done));
}, done));
</script>`;

/* The reply box while the owner types (Amendment 2026-12-05 (2)), in a thread or Direct at width w, with the fixture `f`
   padded to more than a screen. Text of 1, 5 and 12 short lines is put in the box: its height in lines (less padding and
   border) and whether it scrolls are read, and where the first post stands. Then two lines are typed, the box has focus
   and a part of the text is selected, and a post arrives (/follow-grow, then a poll): the post is drawn and the box is
   the same element, focused, with the same text, cursor and selection. */
const typingHarness = (w, hash, f) => `<!doctype html><meta charset="utf-8"><body style="margin:0">
<iframe id="f" style="width:${w}px;height:800px;border:0" src="index.html?fixtures=1#${hash}"></iframe>
<pre id="result"></pre><script>
const f = document.getElementById("f"), out = { heights: {} };
const D = () => f.contentDocument, W = () => f.contentWindow;
const done = msg => { if (msg) out.error = msg; document.getElementById("result").textContent = JSON.stringify(out); };
${settled}
window.onerror = m => done("the harness threw: " + m);
window.onunhandledrejection = e => done("the harness threw: " + (e.reason && e.reason.message || e.reason));
${pageWait}
const items = () => [...D().querySelectorAll('#thread #posts [id^="post-"], #thread #chat-posts .trow')];
const put = (ta, text) => { ta.value = text; ta.setSelectionRange(text.length, text.length); ta.dispatchEvent(new (W().InputEvent)("input", { inputType: "insertText", bubbles: true })); };
wait("the box and the posts", () => D().querySelector("#thread #reply-text") && items().length > 10, () => settled(W(), () => {
  const ta = D().querySelector("#thread #reply-text"), cs = W().getComputedStyle(ta);
  const extra = ["paddingTop", "paddingBottom", "borderTopWidth", "borderBottomWidth"].reduce((a, k) => a + parseFloat(cs[k]), 0), line = parseFloat(cs.lineHeight);
  put(ta, "");   // a draft another harness left in the shared profile, and the line under the box it brings, go first
  for (const n of [1, 5, 12]) {
    const first = items()[0].getBoundingClientRect().top;
    put(ta, Array.from({ length: n }, (_, i) => "line " + (i + 1)).join("\\n"));
    out.heights[n] = { lines: (ta.getBoundingClientRect().height - extra) / line, scrolls: ta.scrollHeight > ta.clientHeight + 1, moved: items()[0].getBoundingClientRect().top - first };
  }
  put(ta, "half a thought\\nand the rest of it");
  ta.focus(); ta.setSelectionRange(5, 12, "forward");
  const n = items().length;
  fetch("/follow-grow?f=${f}").then(() => { W().refresh(); wait("the new post", () => items().length > n, () => {
    const now = D().querySelector("#thread #reply-text");
    out.arrived = { same: now === ta, focused: D().activeElement === ta, value: ta.value, start: ta.selectionStart, end: ta.selectionEnd, dir: ta.selectionDirection };
    // Reopened from the list, a multi-line draft fills the box at once, though on the phone the column was hidden as it was drawn.
    put(ta, Array.from({ length: 5 }, (_, i) => "draft " + (i + 1)).join("\\n"));
    if (!"${hash}".includes("topic")) { put(ta, ""); return done(); }
    const back = W().location.hash;
    W().location.hash = "needs";
    wait("the list", () => !D().querySelector("#thread #reply-text"), () => {
      W().location.hash = back;
      wait("the reopened box", () => D().querySelector("#thread #reply-text") && D().querySelector("#thread #reply-text").getClientRects().length, () => {
        const t2 = D().querySelector("#thread #reply-text");
        out.reopened = { lines: (t2.getBoundingClientRect().height - extra) / line, value: t2.value };
        put(t2, ""); done();
      });
    });
  }); });
}, done));
</script>`;

const menuHarness = w => `<!doctype html><meta charset="utf-8"><body style="margin:0">
<iframe id="f" style="width:${w}px;height:800px;border:0" src="index.html?fixtures=1#needs/topic/10"></iframe>
<pre id="result"></pre><script>
const f = document.getElementById("f"), out = {};
const D = () => f.contentDocument, W = () => f.contentWindow;
const done = msg => { if (msg) out.error = msg; document.getElementById("result").textContent = JSON.stringify(out); };
${settled}
window.onerror = m => done("the harness threw: " + m);
${pageWait}
const R = e => e.getBoundingClientRect();
const seen = e => e && e.checkVisibility() && R(e).width > 0;
const key = (k, mods) => D().activeElement.dispatchEvent(new (W().KeyboardEvent)("keydown", { key: k, bubbles: true, cancelable: true, ...mods }));
const sheet = () => { const s = D().getElementById("sheet"); return { open: s.open, acts: [...s.querySelectorAll("button")].map(b => b.textContent.trim()) }; };
wait("the thread", () => D().getElementById("post-14") && D().querySelector("#thread > header.one .people"), () => settled(W(), () => {
  const head = D().querySelector("#thread > header"), ttl = D().getElementById("thread-title"), h = R(head), t = R(ttl), cs = e => W().getComputedStyle(e);
  const parts = [...head.querySelectorAll(":scope > div a, :scope > div button, :scope > button")].filter(seen).map(b => ({ text: b.innerText.trim() || b.getAttribute("aria-label"), left: R(b).left, top: R(b).top, bottom: R(b).bottom, border: ["Top", "Right", "Bottom", "Left"].map(k => cs(b)["border" + k + "Width"]).join(" ") }));
  out.header = { height: h.height, title: ttl.textContent, tip: ttl.title, titleHeight: t.height, line: parseFloat(cs(ttl).lineHeight) || parseFloat(cs(ttl).fontSize) * 1.3,
    cut: ttl.scrollWidth > ttl.clientWidth, ellipsis: cs(ttl).textOverflow, oneRow: parts.every(p => p.top < t.bottom && p.bottom > t.top), parts: parts.map(p => p.text),
    inOrder: parts.every((p, k) => k === 0 || p.left > parts[k - 1].left), borders: parts.map(p => p.border), rule: cs(head).borderBottomWidth,
    pageScroll: D().documentElement.scrollWidth <= D().documentElement.clientWidth };
  out.intro = !!D().getElementById("thread-intro");
  // The whole title: pressing the title, then again; Escape; a scroll.
  const panel = () => D().getElementById("thread-full"), open = () => !!panel() && seen(panel()), title = () => D().getElementById("thread-title");
  const posts = D().getElementById("posts"), box = cs(posts).overflowY === "auto" && posts.scrollHeight > posts.clientHeight ? posts : D().scrollingElement;
  title().click();
  out.full = { shown: open(), text: panel().textContent, under: Math.abs(R(panel()).top - R(D().querySelector("#thread > header")).bottom) <= 1,
    lines: Math.round(R(panel()).height / parseFloat(cs(panel()).lineHeight)), focus: D().activeElement === title() };
  title().click();
  out.full.again = !open();
  title().click(); title().focus();
  key("Escape");
  out.full.escape = !open() && !!D().getElementById("posts");
  title().click();
  // Under virtual time headless Chrome runs no rendering steps, so a scroll fires no event by itself: each scroll below
  // moves the real scroller and then sends the event the browser would.
  const scrollTo = y => { box.scrollTop = y; (box === D().scrollingElement ? D() : box).dispatchEvent(new (W().Event)("scroll")); };
  scrollTo(Math.max(0, box.scrollTop - 120));
  wait("the scroll to close the whole title", () => !open(), () => {
    out.full.scroll = true;
    // The shadow: none at the top, one once scrolled.
    scrollTo(0);
    wait("the bar at the top", () => !D().querySelector("#thread > header").classList.contains("scrolled"), () => {
      out.shadow = { top: cs(D().querySelector("#thread > header")).boxShadow };
      scrollTo(300);
      wait("the bar scrolled", () => D().querySelector("#thread > header").classList.contains("scrolled"), () => {
        out.shadow.scrolled = cs(D().querySelector("#thread > header")).boxShadow;
        // The marks, by keyboard: focus names every member; a press (Enter on a focused button) lists them.
        const people = D().querySelector("#thread > header .people");
        if (seen(people)) {
          people.focus();
          const tip = people.querySelector(".tip");
          out.people = { focused: D().activeElement === people, tip: seen(tip) ? tip.textContent : null, label: people.getAttribute("aria-label") };
          // Enter on the focused marks, as a key and not a click: the page takes the key (so the browser's own press does not
          // open the list a second time) and the list opens.
          const enter = people.dispatchEvent(new (W().KeyboardEvent)("keydown", { key: "Enter", bubbles: true, cancelable: true }));
          out.people.enter = !enter && D().getElementById("sheet").open;
          out.people.marks = people.querySelectorAll(".mark").length;
          out.people.list = [...D().querySelectorAll("#sheet .peoplelist li")].map(li => li.textContent.trim());
          D().getElementById("sheet").close();
        }
        // ⋯: the thread's actions; under 900px the place and the members lead.
        D().querySelector("#thread > header .dots").click();
        const body = D().getElementById("sheet-body");
        out.dots = { ...sheet(), lead: [...body.children].slice(0, 2).map(e => e.textContent.trim()), link: body.querySelector(".sheetplace a") && body.querySelector(".sheetplace a").getAttribute("href") };
        D().getElementById("sheet").close();
        after();
      });
    });
  });
}, done));
function after() {
  {
    const p = D().getElementById("post-14"), bar = p.querySelector(".pbar");
    const look = () => ({ display: getComputedStyle(bar).display, visibility: getComputedStyle(bar).visibility });
    out.reply = { before: look() };
    p.focus();
    out.reply.focused = look();
    out.reply.postFocused = D().activeElement === p;
    // Under 900px the keys open the sheet; from 900px the post's menu, and no dialog.
    const menu = () => { const m = D().getElementById("pmenu"); return { open: !m.hidden, acts: [...m.querySelectorAll('[role="menuitem"] .ml')].map(b => b.textContent.trim()) }; };
    const acts = () => ({ ...(${w} < 900 ? sheet() : menu()), dialog: D().getElementById("sheet").open });
    const shut = () => { if (!D().getElementById("pmenu").hidden) key("Escape"); D().getElementById("sheet").close(); };
    out.keys = {};
    key("ContextMenu");
    out.keys.menu = acts(); shut();
    p.focus(); key("F10", { shiftKey: true });
    out.keys.shiftF10 = acts();
    [...D().querySelectorAll("#sheet button, #pmenu button")].find(b => b.textContent.trim().startsWith("Reply")).click();
    wait("the quoted post", () => /Replying to/.test(D().querySelector("#thread .ctop").textContent), () => {
      out.quoted = D().querySelector("#thread .ctop .quoting").textContent.trim();
      out.box = D().activeElement && D().activeElement.id;
      done();
    });
  }
}
</script>`;
/* Quoting a part of a post at width w (Amendment 2026-12-07 (17)). */
const quoteHarness = w => `<!doctype html><meta charset="utf-8"><body style="margin:0">
<iframe id="f" style="width:${w}px;height:800px;border:0" src="index.html?fixtures=1#needs/topic/10"></iframe>
<pre id="result"></pre><script>
const f = document.getElementById("f"), out = {};
const D = () => f.contentDocument, W = () => f.contentWindow;
const done = msg => { if (msg) out.error = msg; document.getElementById("result").textContent = JSON.stringify(out); };
${settled}
window.onerror = m => done("the harness threw: " + m);
${pageWait}
const R = e => e.getBoundingClientRect();
const text = id => { const w = D().createTreeWalker(D().querySelector("#post-" + id + " .text"), NodeFilter.SHOW_TEXT); let n; while ((n = w.nextNode())) if (n.data.trim().length > 12) return n; };
const pick = (a, b) => { const r = D().createRange(); r.setStart(a, 0); r.setEnd(b, 12); const s = W().getSelection(); s.removeAllRanges(); s.addRange(r); return r; };
const btn = () => D().getElementById("quote");
const shown = () => !btn().hidden && R(btn()).height > 0;
const key = k => D().activeElement.dispatchEvent(new (W().KeyboardEvent)("keydown", { key: k, bubbles: true, cancelable: true }));
wait("the thread", () => D().getElementById("post-14") && text(14) && text(12) && D().getElementById("reply-text"), () => settled(W(), () => {
  const box = D().getElementById("reply-text");   // one browser profile runs every width: start from an empty draft
  box.value = ""; box.dispatchEvent(new (W().Event)("input", { bubbles: true }));
  D().getElementById("post-14").scrollIntoView({ block: "center" });
  const r = pick(text(14), text(14));
  wait("Quote beside the selection", shown, () => {
    const a = R(r), q = R(btn());
    out.one = { below: q.top >= a.bottom, above: q.bottom <= a.top, inPage: q.left >= 0 && q.right <= W().innerWidth && q.top >= 0 && q.bottom <= W().innerHeight, label: btn().textContent };
    pick(text(12), text(14));
    wait("no Quote over two posts", () => !shown(), () => {
      out.two = { hidden: true };
      D().getElementById("post-14").scrollIntoView({ block: "center" });
      pick(text(14), text(14));
      wait("Quote again", shown, () => {
        btn().click();
        wait("the quote in the box", () => /^> /.test(D().getElementById("reply-text").value), () => {
          const ta = D().getElementById("reply-text");
          out.quoted = { value: ta.value, box: D().activeElement === ta, replying: D().querySelector("#thread .ctop").textContent.trim(), selection: W().getSelection().toString(), hidden: !shown() };
          if (${w} < 900) return done();
          const p = D().getElementById("post-15");
          p.scrollIntoView({ block: "center" });
          pick(text(15), text(15)); p.focus(); key("ContextMenu");
          const s = D().getElementById("pmenu");
          out.menu = { open: !s.hidden, dialog: D().getElementById("sheet").open, acts: [...s.querySelectorAll('[role="menuitem"] .ml')].map(b => b.textContent.trim()) };
          const q = s.querySelector("[data-quote]");
          if (!q) return done();
          q.click();
          wait("the second quote", () => ta.value !== out.quoted.value, () => { out.second = { value: ta.value, box: D().activeElement === ta, replying: D().querySelector("#thread .ctop").textContent.trim() }; done(); });
        });
      });
    });
  });
}, done));
</script>`;
/* Text cut short, at width w (D-362-1): in thread 75, post 76 is a long post whose rest is three lines, post 78 a
   question whose code excerpt shows 3 of 12 lines, and post 79, the newest, a long post whose rest is taller than the
   screen. Posts follow the first two, so closing them cannot meet the end of the thread, where the browser itself would
   pull the thread down. For each:
   closed, its opening control follows the first part and the rest is hidden; Enter on it is left to the button, and
   pressed, "Show less" is after the last line of the rest, with no control above the opened text, and has focus. Then
   "Show less" is pressed where it stands at the foot: the post folds and its opening control is fully between the sticky
   header and the composer, with focus; when it already was, nothing scrolled. */
const foldHarness = w => `<!doctype html><meta charset="utf-8"><body style="margin:0">
<iframe id="f" style="width:${w}px;height:800px;border:0" src="index.html?fixtures=1#needs/topic/75"></iframe>
<pre id="result"></pre><script>
const f = document.getElementById("f"), out = {};
const D = () => f.contentDocument, W = () => f.contentWindow;
const done = msg => { if (msg) out.error = msg; document.getElementById("result").textContent = JSON.stringify(out); };
${settled}
window.onerror = m => done("the harness threw: " + m);
${pageWait}
const R = e => e.getBoundingClientRect();
const posts = () => D().querySelector("#thread #posts");
const pos = () => posts().scrollTop + D().scrollingElement.scrollTop;
const clear = () => {
  const p = R(posts()), head = D().querySelector("#thread > header"), foot = D().querySelector("#thread .composer, #thread > .archbar");
  return { top: Math.max(p.top, 0, head ? R(head).bottom : 0), bottom: Math.min(p.bottom, W().innerHeight, foot ? R(foot).top : Infinity) };
};
const fully = e => { const r = R(e), v = clear(); return r.height > 0 && r.top >= v.top - 1 && r.bottom <= v.bottom + 1; };
const seen = e => !!e && e.checkVisibility();
const ctl = e => ({ tag: e.tagName, type: e.type, tab: e.tabIndex, disabled: e.disabled, expanded: e.getAttribute("aria-expanded"), label: e.textContent.trim() });
const one = (id, then) => {
  const post = D().getElementById("post-" + id), fold = post.querySelector(".fold"), more = fold.querySelector('[data-fold-to="open"]');
  const rest = fold.querySelector(".foldrest"), less = rest.querySelector('[data-fold-to="close"]'), o = out[id] = {};
  const before = fold.previousElementSibling;
  o.closed = { more: ctl(more), moreShown: seen(more), restShown: seen(rest), lessShown: seen(less), afterFirstPart: !!before && R(more).top >= R(before).bottom - 1 };
  more.scrollIntoView({ block: "center" });
  more.focus();
  const enter = new (W().KeyboardEvent)("keydown", { key: "Enter", bubbles: true, cancelable: true }), space = new (W().KeyboardEvent)("keydown", { key: " ", bubbles: true, cancelable: true });
  more.dispatchEvent(enter); more.dispatchEvent(space);
  o.keys = { focused: D().activeElement === more, enterLeft: !enter.defaultPrevented, spaceLeft: !space.defaultPrevented };
  more.click();
  const last = less.previousElementSibling, above = [...post.querySelectorAll(".foldbtn, summary")].filter(b => seen(b) && R(b).top < R(rest).top);
  o.open = { less: ctl(less), moreShown: seen(more), lessShown: seen(less), lessLast: rest.lastElementChild === less, afterLastLine: !!last && R(less).top >= R(last).bottom - 1,
    above: above.length, focus: D().activeElement === less, restTaller: R(rest).height > clear().bottom - clear().top };
  less.scrollIntoView({ block: "center" });
  const v = clear(), r = R(less);
  if (r.top < v.top || r.bottom > v.bottom) { const b = getComputedStyle(posts()).overflowY === "auto" ? posts() : D().scrollingElement; b.scrollTop += r.bottom - v.bottom + 4; }
  // What the app sees when it decides: Show more's box, measured at once after the fold flips (the browser may move the
  // thread itself as the folded part comes back, so the position before the press says nothing).
  let seenAt = null, wasClear = null;
  const get = more.getBoundingClientRect.bind(more);
  more.getBoundingClientRect = () => { const r = get(); if (!seenAt) { seenAt = pos(); const v = clear(); wasClear = r.height > 0 && r.top >= v.top - 1 && r.bottom <= v.bottom + 1; } return r; };
  o.atFoot = { lessInView: fully(less) };
  less.focus(); less.click();
  o.after = { moreShown: seen(more), restShown: seen(rest), moreInView: fully(more), focus: D().activeElement === more, moved: seenAt !== null && pos() !== seenAt, needed: wasClear === false };
  then();
};
wait("the thread", () => [76, 78, 79].every(id => D().querySelector("#post-" + id + " .fold")) && posts(), () => settled(W(), () => one(79, () => one(76, () => one(78, () => done()))), done));
</script>`;
/* "All threads" over 45 threads (the fixture padded): 20 rows, then 40 and 45 after two presses of "Show older", which
   is then gone (t-379). */
const pagingHarness = w => `<!doctype html><meta charset="utf-8"><body style="margin:0">
<iframe id="f" style="width:${w}px;height:900px;border:0" src="index.html?fixtures=1#all"></iframe>
<pre id="result"></pre><script>
const f = document.getElementById("f"), D = () => f.contentDocument, out = { counts: [] };
const rows = () => D().querySelectorAll("#list [data-row]").length, more = () => D().querySelector("#list [data-list-older]");
const done = msg => { if (msg) out.error = msg; document.getElementById("result").textContent = JSON.stringify(out); };
${pageWait}
const press = (want, then) => { const b = more(); if (!b) return done("no Show older before " + want); b.click(); wait(want + " rows", () => rows() >= want, () => { out.counts.push(rows()); then(); }); };
f.addEventListener("load", () => wait("the first page", () => rows() > 0 && more(), () => {
  out.counts.push(rows()); out.label = more().textContent.trim();
  press(40, () => press(45, () => wait("Show older to go", () => !more(), () => { out.counts.push(rows()); out.gone = true; done(); })));
}));
</script>`;
/* The shared settle step's own check (t-429): the page settles, its faces loaded, and a box that moves every 50 ms
   never does. */
const settleHarness = `<!doctype html><meta charset="utf-8"><body style="margin:0">
<iframe id="still" style="width:390px;height:400px;border:0" src="index.html?fixtures=1#needs/topic/10"></iframe>
<iframe id="moving" style="width:390px;height:400px;border:0" srcdoc="<div id=m style=height:10px></div>"></iframe>
<pre id="result"></pre><script>
${settled}
const out = {}, done = () => { document.getElementById("result").textContent = JSON.stringify(out); };
const W = id => document.getElementById(id).contentWindow;
onload = () => {
  setInterval(() => { const m = W("moving").document.getElementById("m"); m.style.height = (m.offsetHeight % 40 + 11) + "px"; }, 50);
  settled(W("still"), () => { out.still = { settled: true, faces: [...W("still").document.fonts].map(x => x.status) };
    settled(W("moving"), () => { out.moving = "settled"; done(); }, e => { out.moving = e; done(); }); }, e => { out.still = e; done(); });
};
</script>`;
/* The thread fixture padded to 45 threads for the paging harness: 33 more, each with its own newest post. */
function paddedThreads(d) {
  const t = d.topics[0];
  for (let i = 1; d.topics.length < 45; i++) d.topics.push({ ...t, id: 5000 + i, title: `Padded thread ${i}`, owes: [], unread: false, last_id: 10000 + i, last_at: t.last_at + i * 60000 });
  return d;
}
/* A long thread, or a long Direct page, for the follow harness: the fixture padded to more than a screen, plus `added`. */
const longText = i => `Post ${i}. ` + "A line of the thread that takes some room on the page, so that the thread is longer than a screen. ".repeat(4);
const FOLLOW = {
  "/fixtures/threads/70.json": "thread", "/fixtures/threads/90.json": "thread", "/fixtures/direct/coordinator.json": "dm"
};
function padded(kind, d, added) {
  if (kind === "thread") {
    const last = d.posts[d.posts.length - 1], role = d.members.find(m => m !== "owner");
    for (let i = 1; i <= 24 + added; i++) {
      const text = longText(i);
      d.posts.push({ ...last, id: last.id + i, at: last.at + i * 60000, sender: role, kind: "reply", text, headline: text.slice(0, 40), tags: [], cc: [], reply_to: null, question: null, answered: null, picked_up: [], picked_up_by_all: false });
    }
    d.last_id = d.posts[d.posts.length - 1].id; d.last_at = d.posts[d.posts.length - 1].at;
    return d;
  }
  const t = d.topics[d.topics.length - 1];
  for (let i = 1; i <= 24 + added; i++) d.topics.push({ ...t, id: 2000 + i, title: `Thread ${i}`, last: longText(i), root_text: longText(i), last_id: t.last_id + i, last_at: t.last_at + i * 60000 });
  d.next_before = t.id;   // "Show older" is offered
  return d;
}
/* The /anchor-step changes, applied in order to a padded fixture: a row added at the top, the bottom row removed, the
   second row grown. */
function anchored(kind, d, done) {
  const rows = kind === "thread" ? d.posts : d.topics;
  for (const s of done) {
    if (s === "top") rows.unshift(kind === "thread" ? { ...rows[0], id: rows[0].id - 1 } : { ...rows[0], id: 1, title: "Older than any" });
    if (s === "bottom") rows.pop();
    if (s === "grow") rows[1] = kind === "thread" ? { ...rows[1], text: rows[1].text + "\n\n" + longText(40).repeat(6) } : { ...rows[1], title: "long ".repeat(200), root_text: "long ".repeat(200) };
  }
  return d;
}
/* The page before a Direct page's first, served once after /follow-older: threads that started earlier, each holding a
   post newer than any on the first page. */
function olderPage(d) {
  const t = d.topics[0];
  return { ...d, topics: [1, 2, 3].map(i => ({ ...t, id: 10 + i, title: `Older thread ${i}`, last_id: 900000 + i })), next_before: null };
}

(async () => {
  const far = await serve((req, res) => { farLog.push(req.url); res.writeHead(404).end(); });
  const farLog = [];
  const farUrl = `http://127.0.0.1:${far.address().port}`;
  const nearLog = [], added = {}, older = new Set(), anchorSteps = {};
  const runEvents = [];   // run 14's events, as /run-grow adds them
  let pad45 = false;
  const near = await serve((req, res) => {
    const url = new URL(req.url, "http://x");
    nearLog.push(url.pathname);
    if (url.pathname === "/follow.html") return res.writeHead(200, { "content-type": "text/html" }).end(followHarness(url.searchParams.get("w"), url.searchParams.get("hash"), url.searchParams.get("f")));
    if (url.pathname === "/anchor.html") return res.writeHead(200, { "content-type": "text/html" }).end(anchorHarness(url.searchParams.get("w"), url.searchParams.get("hash"), url.searchParams.get("f")));
    if (url.pathname === "/anchor-step") { const f = url.searchParams.get("f"); (anchorSteps[f] = anchorSteps[f] || []).push(url.searchParams.get("s")); return res.writeHead(204).end(); }
    if (url.pathname === "/follow-older") { older.add(url.searchParams.get("f")); return res.writeHead(204).end(); }
    if (url.pathname === "/follow-grow") { const f = url.searchParams.get("f"); added[f] = (added[f] || 0) + 1; return res.writeHead(204).end(); }
    if (url.pathname === "/run.html") return res.writeHead(200, { "content-type": "text/html" }).end(runHarness(url.searchParams.get("w")));
    if (url.pathname === "/run-grow") { const n = runEvents.length, lines = Number(url.searchParams.get("lines")); runEvents.push({ run: 14, n, at: 1765380600000 + n * 1000, kind: "said", text: Array.from({ length: lines }, (_, i) => `event ${n} line ${i}`).join("\n"), meta: {} }); return res.writeHead(204).end(); }
    if (url.pathname === "/paging.html") return res.writeHead(200, { "content-type": "text/html" }).end(pagingHarness(url.searchParams.get("w")));
    if (url.pathname === "/harness.html") return res.writeHead(200, { "content-type": "text/html" }).end(harness);
    if (url.pathname === "/typing.html") return res.writeHead(200, { "content-type": "text/html" }).end(typingHarness(url.searchParams.get("w"), url.searchParams.get("hash"), url.searchParams.get("f")));
    if (url.pathname === "/files.html") return res.writeHead(200, { "content-type": "text/html" }).end(filesHarness(Number(url.searchParams.get("w")), url.searchParams.get("hash")));
    if (url.pathname === "/box.html") return res.writeHead(200, { "content-type": "text/html" }).end(boxHarness(url.searchParams.get("w"), url.searchParams.get("hash"), url.searchParams.get("role") || "design"));
    if (url.pathname === "/question.html") return res.writeHead(200, { "content-type": "text/html" }).end(questionHarness(Number(url.searchParams.get("w")), url.searchParams.get("hash")));
    if (url.pathname === "/cards.html") return res.writeHead(200, { "content-type": "text/html" }).end(cardsHarness(Number(url.searchParams.get("w"))));
    if (url.pathname === "/spacing.html") return res.writeHead(200, { "content-type": "text/html" }).end(spacingHarness(Number(url.searchParams.get("w")), url.searchParams.get("hash")));
    if (url.pathname === "/confirm.html") return res.writeHead(200, { "content-type": "text/html" }).end(confirmHarness);
    if (url.pathname === "/settings.html") return res.writeHead(200, { "content-type": "text/html" }).end(settingsHarness(Number(url.searchParams.get("w"))));
    if (url.pathname === "/nav.html") return res.writeHead(200, { "content-type": "text/html" }).end(navHarness);
    if (url.pathname === "/column.html") return res.writeHead(200, { "content-type": "text/html" }).end(columnHarness(Number(url.searchParams.get("w"))));
    if (url.pathname === "/menu.html") return res.writeHead(200, { "content-type": "text/html" }).end(menuHarness(url.searchParams.get("w")));
    if (url.pathname === "/quote.html") return res.writeHead(200, { "content-type": "text/html" }).end(quoteHarness(Number(url.searchParams.get("w"))));
    if (url.pathname === "/entry.html") return res.writeHead(200, { "content-type": "text/html" }).end(entryHarness(Number(url.searchParams.get("w"))));
    if (url.pathname === "/showmore.html") return res.writeHead(200, { "content-type": "text/html" }).end(showMoreHarness);
    if (url.pathname === "/fold.html") return res.writeHead(200, { "content-type": "text/html" }).end(foldHarness(Number(url.searchParams.get("w"))));
    if (url.pathname === "/late.html") return res.writeHead(200, { "content-type": "text/html" }).end(lateHarness);
    if (url.pathname === "/settle.html") return res.writeHead(200, { "content-type": "text/html" }).end(settleHarness);
    if (url.pathname === "/activity.html") return res.writeHead(200, { "content-type": "text/html" }).end(activityHarness);
    const file = path.join(__dirname, path.normalize(url.pathname).replace(/^(\.\.[\\/])+/, ""));
    if (!file.startsWith(__dirname) || !fs.existsSync(file) || fs.statSync(file).isDirectory()) return res.writeHead(404).end();
    const type = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".json": "application/json" }[path.extname(file)] || "application/octet-stream";
    let body = fs.readFileSync(file);
    // The page's own Content-Security-Policy would block these requests before the parser mattered: take it off, so
    // only the way posts are drawn is on trial.
    if (url.pathname === "/index.html") body = body.toString().replace(/<meta http-equiv="Content-Security-Policy"[^>]*>/, "");
    if (url.pathname === "/fixtures/threads/10.json") {
      const d = JSON.parse(body);
      const hostile = [`<img src="${farUrl}/raw-img.png">`, `<iframe src="${farUrl}/raw-frame"></iframe>`, `<script src="${farUrl}/raw.js"></script>`,
        `<link rel="stylesheet" href="${farUrl}/raw.css">`, `<svg onload="fetch('${farUrl}/raw-svg')"></svg>`, `<img src=x onerror="fetch('${farUrl}/raw-onerror')">`,
        `![a diagram](${farUrl}/md-img.png)`, `[run it](javascript:fetch('${farUrl}/js-link'))`, `[open it](data:text/html,<script src="${farUrl}/data-link"></script>)`].join("\n");
      d.posts.find(p => p.id === 12).text += "\n\n" + hostile;
      // A card whose note, labels and button hold the same: a question to a role, so it draws read-only and the owed one stays last.
      const q = d.posts.find(p => p.id === 18), one = hostile.replace(/\n/g, " ");
      d.posts.splice(d.posts.indexOf(q), 0, { ...q, id: 97, to: "flywheel", card_text: "", card: { v: 1, fields: [{ type: "note", text: hostile }, { key: "t", type: "text", label: one },
        { key: "c", type: "check", label: one }, { key: "p", type: "pick", label: one, many: true, options: [{ label: one, value: "a" }, { label: one, value: "b" }] }],
        buttons: [{ id: "go", label: one, says: "Go" }], values: { t: hostile, c: false, p: [] } } });
      d.title = TITLE;
      d.posts.push({ ...d.posts.find(p => p.id === 14), id: 99, text: `A wide table and a long code line.\n\n${wide}\n\n${longCode}\n\n${"─".repeat(65)}`, headline: "A wide table and a long code line." });
      d.posts.push({ ...d.posts.find(p => p.id === 14), id: 98, sender: "yardd", kind: "alert", card_rule: true, headline: "Fix it (t-5) is stopped: CI failed",
        text: "Fix it (t-5) is stopped: CI failed\n\nIt waits on you.", detail: "seen: " + "a_long_unbroken_log_line_".repeat(12) + "\n**not bold**" });
      body = JSON.stringify(d);
    }
    if (url.pathname === "/fixtures/threads/75.json") {   // the fold harness: a long post that fits, a code excerpt, then a long post taller than the screen
      const d = JSON.parse(body), base = d.posts.find(p => p.id === 76), lines = (n, w) => Array.from({ length: n }, (_, i) => `line ${i} ` + "x".repeat(w)).join("\n");
      base.text = lines(41, 40) + "\n\nThe end, in three lines.\nSecond.\nThird."; base.headline = "line 0";
      d.posts.push({ ...base, id: 78, at: base.at + 120000, kind: "question", to: "owner", text: "Push this?", headline: "Push this?",
          question: { context: [], options: [], recommendation: "Push it.", diffs: [{ path: ".github/workflows/a.yml", text: lines(12, 20).replace(/^/gm, "+") + "\n", shown: 3 }] } },
        { ...base, id: 79, at: base.at + 180000, text: lines(100, 40) });
      d.last_id = 79;
      body = JSON.stringify(d);
    }
    if (url.pathname === "/fixtures/threads/50.json") {   // the spacing harness: the thread's root a day before its replies, so a day line follows a post
      const d = JSON.parse(body);
      d.posts[0].at -= 86400000;
      body = JSON.stringify(d);
    }
    if (url.pathname === "/fixtures/sessions/14/events.json") { const d = JSON.parse(body); d.events = runEvents.slice(); d.run.events = d.events.length; body = JSON.stringify(d); }
    if (pad45 && url.pathname === "/fixtures/threads.json") body = JSON.stringify(paddedThreads(JSON.parse(body)));
    // A page before (?before=) holds only threads that started earlier, as yardd's would: never one /follow-grow added,
    // which a page before fetched while the top of a Direct page shows would otherwise bring in as older (t-426).
    const before = url.searchParams.has("before");
    if (FOLLOW[url.pathname] && before && older.delete(url.pathname)) body = JSON.stringify(olderPage(JSON.parse(body)));
    else if (FOLLOW[url.pathname]) body = JSON.stringify(anchored(FOLLOW[url.pathname], padded(FOLLOW[url.pathname], JSON.parse(body), before ? 0 : added[url.pathname] || 0), anchorSteps[url.pathname] || []));
    res.writeHead(200, { "content-type": type }).end(body);
  });
  const base = `http://127.0.0.1:${near.address().port}`;
  const profile = fs.mkdtempSync(path.join(os.tmpdir(), "yard-chrome-"));
  let failed = null, stopChrome, port;
  // Each page opens in a browser context of its own on this one Chrome (t-685); media emulates a device setting.
  const dump = (url, media = [], budget = PAGE_MS) => dumpPage(port, url, { budget, media, ms: WAIT_MS });
  try {
    ({ stop: stopChrome, port } = await launchDevtools(chrome, ["--headless=new", "--disable-gpu", "--no-sandbox", "--no-first-run", `--user-data-dir=${profile}`, "--remote-debugging-port=0", "about:blank"], profile,
      { probe: async port => (await openPage(port)).close() }));
    // Control: a raw <img> to the far origin is seen by the far server, so an empty log below means something.
    nearLog.length = 0;
    const ctl = await serve((req, res) => res.writeHead(200, { "content-type": "text/html" }).end(`<!doctype html><pre id="result"></pre><img src="${farUrl}/control.png" onload="result.textContent='seen'" onerror="result.textContent='seen'">`));
    await dump(`http://127.0.0.1:${ctl.address().port}/`, [], 8000);
    ctl.close();
    assert.ok(farLog.includes("/control.png"), "the control image reached the far server: the harness can see a request");
    farLog.length = 0; nearLog.length = 0;

    // The shared settle step waits for the faces and holds out against a page that keeps moving (t-429).
    {
      const o = await dump(`${base}/settle.html`), m = /<pre id="result">([\s\S]*?)<\/pre>/.exec(o);
      assert.ok(m && m[1], "the settle harness wrote a result");
      const v = JSON.parse(m[1].replace(/&quot;/g, '"').replace(/&amp;/g, "&").replace(/&lt;/g, "<").replace(/&gt;/g, ">"));
      assert.ok(v.still && v.still.settled && v.still.faces.length > 0 && v.still.faces.every(x => x === "loaded"), "a still page settles with its faces loaded: " + m[1]);
      assert.match(String(v.moving), /^never settled/, "a page that keeps moving never settles: " + m[1]);
      farLog.length = 0; nearLog.length = 0;
    }
    // A wait that begins late in a page ends inside its budget, naming what it waited for; a condition that never answers
    // fails the shared wait naming it. The second keeps an explicit 100 ms bound: its subject is the bound itself.
    {
      const o = await dump(`${base}/late.html`), m = /<pre id="result">([\s\S]*?)<\/pre>/.exec(o);
      assert.ok(m && /timed out waiting for a thing that never comes/.test(m[1]), "a wait begun 10 s into a page names itself when it times out: " + (m && m[1]));
      // A page is dumped as its result is written, not when its budget is spent: a later change to it is not seen (t-685).
      const early = await dump("data:text/html," + encodeURIComponent(`<pre id="result"></pre><script>result.textContent = "first"; setTimeout(() => result.textContent = "later", 1000)</script>`));
      assert.match(early, /<pre id="result">first<\/pre>/, "a page ends at its result: " + early);
      const same = await dump("data:text/html," + encodeURIComponent(`<pre id="result"></pre><script>result.textContent = "first"; result.textContent = "later"</script>`));
      assert.match(same, /<pre id="result">first<\/pre>/, "a result written twice in one task is dumped as first written: " + same);
      await assert.rejects(waitFor("a call with no reply", () => new Promise(() => {}), 100), /timed out after 0\.1s waiting for a call with no reply/);
      farLog.length = 0; nearLog.length = 0;
    }
    // A ready file is read only once it is whole: DevToolsActivePort's port line alone, or part of it, is not enough.
    {
      const dir = fs.mkdtempSync(path.join(os.tmpdir(), "yard-ready-")), file = path.join(dir, "DevToolsActivePort");
      try {
        // Each state is written only after the reader has parsed the one before it, so no assertion rests on a sleep.
        const seen = [], waiting = [];
        const spy = text => { seen.push(text); for (const w of waiting.splice(0)) w(); return parseDevtoolsActivePort(text); };
        const parsed = text => new Promise(r => { const check = () => seen.includes(text) ? r() : waiting.push(check); check(); }).then(() => new Promise(r => setImmediate(r)));
        let got = null; const read = readyFile(file, spy).then(p => { got = p; });
        fs.writeFileSync(file, "4");
        await parsed("4");
        assert.equal(got, null, "a part of the port line is not read");
        fs.writeFileSync(file, "45678\n");
        await parsed("45678\n");
        assert.equal(got, null, "a port line with no socket line after it is not read");
        fs.writeFileSync(file, "45678\n/devtools/browser/abc");
        await read;
        assert.equal(got, 45678, "the whole file gives the port");
      } finally { fs.rmSync(dir, { recursive: true, force: true }); }
    }
    console.log("ok   headless Chrome: the shared settle step waits for the faces and fails on a page that keeps moving; a ready file is read only once it is whole");

    const out = await dump(`${base}/harness.html`);
    const m = /<pre id="result">([\s\S]*?)<\/pre>/.exec(out);
    assert.ok(m, "the harness wrote a result: " + out.slice(0, 300));
    const r = JSON.parse(m[1].replace(/&quot;/g, '"').replace(/&amp;/g, "&").replace(/&lt;/g, "<").replace(/&gt;/g, ">"));
    assert.ok(!r.error, "the harness: " + r.error);
    assert.ok(r.found, "the wide post is on the page");

    // No request leaves the origin, and the origin is asked only for the page's own files.
    assert.deepEqual(farLog, [], "no request reached another origin");
    const own = nearLog.filter(p => p !== "/favicon.ico");
    assert.ok(own.every(p => /^\/(harness\.html|index\.html|app\.css|app\.js|card\.js|origin\.js|marks\.json|auth\/origin|fonts\/[\w-]+\.woff2|vendor\/markdown-it\.min\.js|fixtures\/.*\.json|fixtures\/files\/\d+)$/.test(p)), "the origin was asked for " + own.join(" "));
    assert.equal(r.loaders, 0, "a post draws no img, iframe, script, link, svg, object, embed, source, video or audio");
    assert.equal(r.qcard, 5, "the hostile card is drawn: its text box, its tick box and its two options");
    assert.match(r.qcardText, /<img src=x onerror=/, "a card's note is its text, markup and all");
    assert.equal(r.qcardLoaders, 0, "a card's note and labels draw no link, image, frame, script or svg");

    // 390px: the table and the code scroll inside the post; the page does not scroll sideways.
    assert.ok(r.tables.length === 1 && r.tables[0].scroll > r.tables[0].client, "the wide table scrolls inside the post: " + JSON.stringify(r.tables));
    assert.ok(r.pres.length === 1 && r.pres[0].scroll > r.pres[0].client, "the long code line scrolls inside the post: " + JSON.stringify(r.pres));
    for (const e of r.tables.concat(r.pres)) assert.ok(/^(auto|scroll)$/.test(e.overflowX), "it scrolls on its own, not through its container: " + JSON.stringify(e));
    for (const e of r.tables.concat(r.pres)) assert.ok(e.right <= 390, "a post's table or code ends inside the 390px page: " + JSON.stringify(e));
    // A 65-character run of ─ outside code wraps inside its post rather than widening it (t-361).
    assert.ok(r.rule.length === 1 && r.rule[0].wrap === "anywhere" && r.rule[0].scroll <= r.rule[0].client && r.rule[0].right <= r.rule[0].post,
      "a long word outside code is no wider than its post: " + JSON.stringify(r.rule));
    assert.ok(r.page.scroll <= r.page.client && r.body <= r.page.client, "the page does not scroll sideways: " + JSON.stringify(r));
    assert.ok(r.thread.scroll <= r.thread.client, "the thread does not scroll sideways: " + JSON.stringify(r.thread));
    // A card at 390px: its text is open, its detail closed under "Show the detail"; opened, it is fixed-width text, not
    // Markdown, and a long line scrolls inside the post.
    assert.equal(r.card.closed.open, false, "the detail starts closed: " + JSON.stringify(r.card));
    assert.equal(r.card.closed.summary, "Show the detail");
    assert.equal(r.card.closed.shown, false, "the closed detail is not shown");
    assert.ok(r.card.closed.body > 0, "the card's text is shown open");
    assert.match(r.card.font, /monospace|Menlo|ui-monospace/, "the detail is in the fixed-width face");
    assert.equal(r.card.md, false, "the detail is not drawn as Markdown");
    assert.ok(r.card.opened.length === 1 && r.card.opened[0].scroll > r.card.opened[0].client && r.card.opened[0].right <= 390,
      "the detail's long line scrolls inside the 390px post: " + JSON.stringify(r.card.opened));
    // At 390px a tap on "Show more" reaches it, not the Mute button of the swipe layer under the entry.
    {
      const o = await dump(`${base}/showmore.html`), m = /<pre id="result">([\s\S]*?)<\/pre>/.exec(o);
      assert.ok(m, "the Show more harness wrote a result");
      const v = JSON.parse(m[1].replace(/&quot;/g, '"').replace(/&amp;/g, "&"));
      assert.ok(!v.error, v.error);
      assert.ok(v.swipe, "the entry has its swipe layer: " + m[1]);
      assert.equal(v.hit, "showmore", "the centre of Show more hits Show more: " + m[1]);
    }
    // The activity indicator: a filled, pulsing dot while a role works and a still ring while roles only hold the post;
    // with reduced motion the working dot is filled and does not pulse, the holding one is still a ring.
    const indicators = async flags => {
      const o = await dump(`${base}/activity.html`, flags);
      const m = /<pre id="result">([\s\S]*?)<\/pre>/.exec(o);
      assert.ok(m, "the activity harness wrote a result");
      const v = JSON.parse(m[1].replace(/&quot;/g, '"').replace(/&amp;/g, "&"));
      assert.ok(!v.error, v.error);
      assert.ok(v.working && v.holding, "both indicators are on the page: " + m[1]);
      return v;
    };
    const clear = "rgba(0, 0, 0, 0)";
    for (const [name, flags, pulses] of [["with motion", [], true], ["with reduced motion", [{ name: "prefers-reduced-motion", value: "reduce" }], false]]) {
      const { working, holding } = await indicators(flags);
      assert.ok(working.moving && !holding.moving, name + ": only the working thread moves");
      assert.notEqual(working.fill, clear, name + ": the working indicator is a filled dot: " + JSON.stringify(working));
      assert.equal(holding.fill, clear, name + ": the holding indicator is a ring, not filled: " + JSON.stringify(holding));
      assert.notEqual(holding.border, clear, name + ": the ring has an outline");
      assert.equal(holding.animation, "none", name + ": the ring is still");
      if (pulses) assert.equal(working.animation, "act-pulse", name + ": the working dot pulses");
      else assert.equal(working.animation, "none", name + ": the working dot does not pulse");
    }
    // Where the thread stands, at both widths: a thread, a thread opened in Direct, and a Direct page.
    for (const w of [390, 1280]) {
      for (const [what, hash, f] of [["a thread", "needs/topic/70", "/fixtures/threads/70.json"], ["a thread in Direct", "dm/coordinator/topic/90", "/fixtures/threads/90.json"], ["the Direct page", "dm/coordinator", "/fixtures/direct/coordinator.json"]]) {
        for (const k of Object.keys(added)) delete added[k];
        older.clear();
        const o = await dump(`${base}/follow.html?w=${w}&hash=${encodeURIComponent(hash)}&f=${encodeURIComponent(f)}`);
        const m = /<pre id="result">([\s\S]*?)<\/pre>/.exec(o);
        assert.ok(m, `${what} at ${w}px: the follow harness wrote a result`);
        const v = JSON.parse(m[1].replace(/&quot;/g, '"').replace(/&amp;/g, "&").replace(/&lt;/g, "<").replace(/&gt;/g, ">"));
        const at = `${what} at ${w}px: `, show = " " + m[1];
        assert.ok(!v.error, at + v.error + show);
        assert.ok(v.open.scrolled && v.open.atNewest, at + "it opens at its newest post" + show);
        assert.ok(!v.open.button.shown, at + "no New messages on opening" + show);
        assert.ok(v.follow.atNewest && !v.follow.button.shown, at + "a new post is scrolled to while the newest is in view" + show);
        assert.ok(v.partial0.topShows && !v.partial0.endShows, at + "the newest post's top shows and its end does not" + show);
        for (const [key, how] of [["partial", "scrolled up within the long newest post"], ["up", "scrolled to the top"]]) {
          assert.ok(!v[key].moved && !v[key].newestInView, at + how + ", a new post moves nothing" + show);
          assert.ok(v[key].button.shown && v[key].button.inPage && v[key].button.aboveComposer && v[key].button.label === "New messages", at + how + ", New messages shows at the foot" + show);
          assert.ok(v[key].pressed, at + how + ", pressing New messages goes to the newest post and hides it" + show);
        }
        if (f.includes("/direct/")) assert.ok(v.older && !v.older.button.shown, at + "Show older, with newer posts in older threads, shows no New messages" + show);
      }
    }
    // A running run, at both widths: an append follows a reader at the end, even the one that first outgrows the window, and
    // does not move a reader scrolled up (t-225).
    for (const w of [390, 1280]) {
      runEvents.length = 0;
      const o = await dump(`${base}/run.html?w=${w}`);
      const m = /<pre id="result">([\s\S]*?)<\/pre>/.exec(o);
      assert.ok(m && m[1], `a run at ${w}px: the run harness wrote a result`);
      const v = JSON.parse(m[1].replace(/&quot;/g, '"').replace(/&amp;/g, "&").replace(/&lt;/g, "<").replace(/&gt;/g, ">"));
      const at = `a run at ${w}px: `, show = " " + m[1];
      assert.ok(!v.error, at + v.error + show);
      assert.ok(v.start.end, at + "with no event the reader is at the end" + show);
      assert.ok(v.big.overflows && v.big.same && !v.big.empty, at + "the first event is added to the list that stood, and the run now outgrows the window" + show);
      assert.ok(v.big.end && v.big.top > 0, at + "the first event, which outgrows the window, is scrolled to for a reader at the end" + show);
      assert.equal(v.big.thread, w >= 900, at + "the thread's column scrolls from 900px, else the page" + show);
      assert.equal(v.up.top, 0, at + "an event arriving while the reader is at the top moves nothing" + show);
      assert.ok(v.end.end, at + "an event arriving at the end is followed" + show);
    }
    console.log("ok   headless Chrome: a running run's new event is scrolled to for a reader at the end, including the event that first outgrows the window, and moves nothing for a reader scrolled up, at 390px and 1280px");

    // Scrolled up, rows changing above or below keep the first row on screen in place (t-368).
    for (const w of [390, 1280]) {
      for (const [what, hash, f] of [["a thread", "needs/topic/70", "/fixtures/threads/70.json"], ["the Direct page", "dm/coordinator", "/fixtures/direct/coordinator.json"]]) {
        for (const k of Object.keys(added)) delete added[k];
        for (const k of Object.keys(anchorSteps)) delete anchorSteps[k];
        older.clear();
        const o = await dump(`${base}/anchor.html?w=${w}&hash=${encodeURIComponent(hash)}&f=${encodeURIComponent(f)}`);
        const m = /<pre id="result">([\s\S]*?)<\/pre>/.exec(o);
        assert.ok(m && m[1], `${what} at ${w}px: the anchor harness wrote a result`);
        const v = JSON.parse(m[1].replace(/&quot;/g, '"').replace(/&amp;/g, "&").replace(/&lt;/g, "<").replace(/&gt;/g, ">"));
        const at = `${what} at ${w}px: `, show = " " + m[1];
        assert.ok(!v.error, at + v.error + show);
        for (const [k, how] of [["top", "a row added at the top"], ["bottom", "the bottom row removed"], ["grow", "a row above the screen growing"]]) {
          assert.ok(v[k].before.index > 2, at + how + ": the first row on screen is below the rows that change" + show);
          assert.ok(v[k].after.key === v[k].before.key && Math.abs(v[k].after.at - v[k].before.at) <= 1, at + how + " leaves the first row on screen where it was" + show);
        }
      }
    }
    // The left column at 1280px (t-279), in both device schemes: the rows are on screen in order, Inbox and System open,
    // names are bold exactly while their row holds an unread thread, and the colours follow the device and stay legible.
    const lum = c => { const [r, g, b] = c.match(/[\d.]+/g).slice(0, 3).map(x => { x /= 255; return x <= .03928 ? x / 12.92 : ((x + .055) / 1.055) ** 2.4; }); return .2126 * r + .7152 * g + .0722 * b; };
    const contrast = (a, b) => { const [x, y] = [lum(a), lum(b)].sort((p, q) => q - p); return (x + .05) / (y + .05); };
    for (const [scheme, flags] of [["light", [{ name: "prefers-color-scheme", value: "light" }]], ["dark", [{ name: "prefers-color-scheme", value: "dark" }]]]) {
      const o = await dump(`${base}/nav.html`, flags);
      const m = /<pre id="result">([\s\S]*?)<\/pre>/.exec(o);
      assert.ok(m, `${scheme}: the left column harness wrote a result`);
      const v = JSON.parse(m[1].replace(/&quot;/g, '"').replace(/&amp;/g, "&").replace(/&lt;/g, "<").replace(/&gt;/g, ">")), at = `${scheme}: `, show = " " + m[1];
      assert.ok(!v.error, at + v.error + show);
      assert.equal(v.scheme, scheme, at + "the page follows the device" + show);
      const keys = v.rows.map(r => r.key), want = ["inbox", "Channels", "w/eval", "w/identities", "w/fiber-cutover", "w/release-notes", "w/flaky-tests", "general", "new-work", "new-stream", "Direct", "dm/surveyor", "dm/flywheel", "dm/switchyard", "dm/coordinator", "dm/design", "Yard", "system"];
      const inOrder = want.map(k => keys.indexOf(k));
      assert.ok(inOrder.every((i, n) => i >= 0 && (n === 0 || i > inOrder[n - 1])), at + "the rows are in order: " + keys.join(", ") + show);
      for (const k of want) { const r = v.rows[keys.indexOf(k)]; assert.ok(r.shown, at + k + " is on screen" + show); }
      for (let i = 1; i < v.rows.length; i++) assert.ok(v.rows[i].top >= v.rows[i - 1].top + v.rows[i - 1].height - 1, at + "no row sits over another: " + v.rows[i].key + show);
      assert.ok(v.inboxCurrent, at + "Inbox opens Inbox and is current" + show);
      assert.ok(v.system, at + "System opens System and is current" + show);
      assert.ok(Number(v.weight.coordinator) >= 700 && Number(v.weight.eval) >= 700, at + "an unread row's name is bold" + show);
      assert.ok(Number(v.weight.flywheel) < 700 && Number(v.weight.fiber) < 700, at + "a row with nothing unread is not bold" + show);
      assert.ok(contrast(v.ink, v.base) >= 4.5, at + "names read against the base" + show);
      assert.ok(contrast(v.quiet, v.base) >= 4.5, at + "headings read against the base" + show);
      assert.equal(lum(v.base) < .2, scheme === "dark", at + "the base is " + (scheme === "dark" ? "dark" : "light") + show);
      assert.notEqual(v.live, "none", at + "the session dot has its ring" + show);
      assert.notEqual(v.ind, "rgba(0, 0, 0, 0)", at + "a working role's indicator is drawn" + show);
    }
    // The thread's column (Amendment 2026-12-07 (18)): at 2,400px every part spans the same 1,000px, centred in the pane;
    // at 1,280px the pane less 28px at each side. An event line starts at the posts' text; the owed question spans the column.
    for (const w of [2400, 1280]) {
      const o = await dump(`${base}/column.html?w=${w}`);
      const m = /<pre id="result">([\s\S]*?)<\/pre>/.exec(o);
      assert.ok(m, `${w}px: the column harness wrote a result`);
      const v = JSON.parse(m[1].replace(/&quot;/g, '"').replace(/&amp;/g, "&").replace(/&lt;/g, "<").replace(/&gt;/g, ">")), at = `${w}px: `, show = " " + m[1];
      assert.ok(!v.error, at + v.error + show);
      const pane = v.pane.right - v.pane.left, width = Math.min(1000, pane - 56), left = v.pane.left + (pane - width) / 2;
      if (w === 2400) assert.ok(pane > 1100, at + "the pane is wider than the column" + show);
      else assert.ok(pane < 1056, at + "the pane is narrower than the column and its padding" + show);
      for (const k of ["header", "post", "day", "question", "box"]) {
        assert.ok(Math.abs(v[k].left - left) <= 1 && Math.abs(v[k].right - (left + width)) <= 1, at + k + ` spans the column, ${left} to ${left + width}` + show);
      }
      assert.ok(Math.abs(v.event.left - v.text.left) <= 1 && v.event.right <= left + width + 1, at + "an event line starts at the posts' text" + show);
      assert.equal(v.eventAlign, "left", at + "an event line is left-aligned" + show);
      assert.ok(v.noScroll && v.scrolls, at + "the posts had no scrollbar, then overflow" + show);
      for (const k of ["header", "post", "day", "question", "box"]) {
        assert.ok(Math.abs(v.grown[k].left - left) <= 1 && Math.abs(v.grown[k].right - (left + width)) <= 1, at + k + ` still spans the column after the posts overflow, ${left} to ${left + width}` + show);
      }
    }
    // The question card at both widths (Amendment 2026-12-07 (20)): prose options inset under their key, the recommendation
    // on the recommended option, no For or Against label; an answered card is one row until Show.
    for (const w of [390, 1280]) {
      for (const [what, hash] of [["a question with body options", "needs/topic/1"], ["an older question with for and against", "needs/topic/10"], ["an answered question", "needs/topic/30"]]) {
        const o = await dump(`${base}/question.html?w=${w}&hash=${encodeURIComponent(hash)}`);
        const m = /<pre id="result">([\s\S]*?)<\/pre>/.exec(o);
        assert.ok(m && m[1], `${what} at ${w}px: the question harness wrote a result`);
        const v = JSON.parse(m[1].replace(/&quot;/g, '"').replace(/&amp;/g, "&").replace(/&lt;/g, "<").replace(/&gt;/g, ">")), at = `${what} at ${w}px: `, show = " " + m[1];
        assert.ok(!v.error, at + v.error + show);
        if (hash.endsWith("/1")) {
          assert.deepEqual(v.options.map(x => [x.key, x.paras]), [["A", 3], ["B", 3], ["C", 3]], at + "three options of three paragraphs" + show);
        }
        if (hash.endsWith("/30")) {
          assert.ok(v.folded && v.folded.opts === 0 && v.folded.show === "Show" && v.folded.chip === "A. Move now with 2 workers", at + "folded to a row with the chosen option and Show" + show);
          if (w >= 900) assert.ok(v.folded.height < v.folded.line * 2, at + "the folded card is one row" + show);
          assert.equal(v.hide, "Hide", at + "Show unfolds the card and becomes Hide" + show);
          for (const [k, e] of [["folded", v.foldedEdge], ["unfolded", v.openEdge]]) {
            assert.ok(e && !e.owed && e.shadow === "none" && e.border !== e.lamp && !e.shadow.includes(e.lamp), at + `the ${k} answered card has no yellow edge` + show);
          }
        }
        for (const x of v.options) assert.ok(x.bodyLeft > x.keyLeft + 10 && Math.abs(x.bodyLeft - x.labelLeft) <= 2, at + `option ${x.key}'s prose is inset under its label` + show);
        const recs = v.options.filter(x => x.rec);
        assert.equal(recs.length, 1, at + "one option carries the recommendation" + show);
        assert.ok(recs[0].recFirst && / recommends this\. /.test(recs[0].rec + " ") && !/recommends this\.\s*A\. /.test(recs[0].rec), at + "it opens the recommended option's prose, without its key" + show);
        assert.ok(!v.labels, at + "no For or Against label" + show);
        assert.ok(!v.wider && v.pageScroll, at + "nothing is wider than the card and the page does not scroll sideways" + show);
      }
    }
    // "All threads" pages at both widths (t-379).
    for (const w of [390, 1280]) {
      pad45 = true;
      const o = await dump(`${base}/paging.html?w=${w}`);
      pad45 = false;
      const m = /<pre id="result">([\s\S]*?)<\/pre>/.exec(o);
      assert.ok(m && m[1], `${w}px: the paging harness wrote a result`);
      const v = JSON.parse(m[1].replace(/&quot;/g, '"').replace(/&amp;/g, "&").replace(/&lt;/g, "<").replace(/&gt;/g, ">")), at = `${w}px: `, show = " " + m[1];
      assert.ok(!v.error, at + v.error + show);
      assert.deepEqual(v.counts, [20, 40, 45, 45], at + "All threads shows 20, then 40, then 45" + show);
      assert.equal(v.label, "Show older", at + show);
      assert.ok(v.gone, at + "after the last page Show older is gone" + show);
    }
    // The header and a post's menu at both widths (Amendment 2026-12-07 (16)).
    for (const w of [390, 1280]) {
      const o = await dump(`${base}/menu.html?w=${w}`);
      const m = /<pre id="result">([\s\S]*?)<\/pre>/.exec(o);
      assert.ok(m, `${w}px: the menu harness wrote a result`);
      const v = JSON.parse(m[1].replace(/&quot;/g, '"').replace(/&amp;/g, "&").replace(/&lt;/g, "<").replace(/&gt;/g, ">")), at = `${w}px: `, show = " " + m[1];
      assert.ok(!v.error, at + v.error + show);
      assert.equal(Buffer.byteLength(v.header.title), 120, at + "the title is 120 bytes" + show);
      assert.ok(v.header.cut && v.header.ellipsis === "ellipsis" && v.header.titleHeight <= v.header.line * 1.5, at + "the header's title is one line, cut with an ellipsis" + show);
      assert.ok(v.header.oneRow && v.header.height < 90 && v.header.inOrder, at + "the bar is one row, in order" + show);
      if (w < 900) assert.deepEqual(v.header.parts, ["Back", TITLE, "⋯"], at + "Back, the title and ⋯" + show);
      else assert.deepEqual(v.header.parts, ["Identities", TITLE, "6", "⋯", "Expand thread", "Close thread"], at + "the place, the title, the members' count, ⋯, Expand and Close" + show);
      assert.equal(v.header.tip, TITLE, at + "the title is the bar's tooltip" + show);
      assert.ok(v.header.pageScroll, at + "the page does not scroll sideways" + show);
      assert.equal(v.header.rule, "0px", at + "no rule under the bar" + show);
      assert.ok(v.header.borders.every(b => b === "0px 0px 0px 0px"), at + "no outlined control in the bar" + show);
      assert.equal(v.intro, false, at + "a thread with no ticket or continuation has no first block" + show);
      assert.ok(v.full.shown && v.full.text === TITLE && v.full.under, at + "pressing the title shows the whole title under the bar" + show);
      if (w < 900) assert.ok(v.full.lines >= 2, at + "the whole title wraps" + show);
      assert.ok(v.full.again && v.full.escape && v.full.scroll, at + "pressing it again, Escape and a scroll close it" + show);
      assert.equal(v.shadow.top, "none", at + "no shadow at the top" + show);
      assert.notEqual(v.shadow.scrolled, "none", at + "a shadow once scrolled" + show);
      const names = "You, Surveyor, Design, Switchyard, Flywheel and Coordinator";
      if (w >= 900) {
        assert.ok(v.people.focused && v.people.tip === names && v.people.label === `6 members: ${names}`, at + "focusing the marks names every member" + show);
        assert.ok(v.people.enter && v.people.marks === 6, at + "Enter on the focused marks opens the list, and the bar draws all six marks" + show);
        assert.deepEqual(v.people.list, names.replace(" and ", ", ").split(", "), at + "pressing them lists the members" + show);
      }
      assert.ok(v.dots.open && v.dots.acts.join() === "Rename,Move,Summarise,Mute,✓ Done,Your picture,Cancel", at + "⋯ opens the thread's actions" + show);
      if (w < 900) assert.ok(v.dots.lead[0] === "Identities" && v.dots.link === "#w/identities" && v.dots.lead[1] === names, at + "the sheet starts with the place, as a link, and the members" + show);
      if (w < 900) assert.ok(v.reply.before.display === "none" && v.reply.focused.display === "none", at + "a post has no bar" + show);
      else assert.ok(v.reply.before.visibility === "hidden" && v.reply.focused.visibility === "visible" && v.reply.focused.display !== "none", at + "the bar shows when the post has focus, not before" + show);
      assert.ok(v.reply.postFocused, at + "a post takes focus" + show);
      for (const k of ["menu", "shiftF10"]) {
        if (w < 900) assert.ok(v.keys[k].open && v.keys[k].acts.join() === "Reply,Copy text,Copy link,Cancel", at + k + " opens the sheet" + show);
        else assert.ok(v.keys[k].open && !v.keys[k].dialog && v.keys[k].acts.join() === "Reply,Copy text,Copy link", at + k + " opens the menu, not a dialog" + show);
      }
      assert.match(v.quoted, /^Replying to Design: /, at + "Reply quotes the post" + show);
      assert.equal(v.box, "reply-text", at + "and puts the cursor in the box" + show);
    }
    // Text cut short at both widths (D-362-1): "Show less" at the foot of what it opened; closing brings "Show more" into view.
    let scrolled = false;
    for (const w of [390, 1280]) {
      const o = await dump(`${base}/fold.html?w=${w}`);
      const m = /<pre id="result">([\s\S]*?)<\/pre>/.exec(o);
      assert.ok(m && m[1], `${w}px: the fold harness wrote a result`);
      const v = JSON.parse(m[1].replace(/&quot;/g, '"').replace(/&amp;/g, "&").replace(/&lt;/g, "<").replace(/&gt;/g, ">")), show = " " + m[1];
      assert.ok(!v.error, `${w}px: ` + v.error + show);
      for (const [id, what, label] of [[79, "a long post taller than the screen", "Show more"], [76, "a long post with a short rest", "Show more"], [78, "a code excerpt", "9 more lines"]]) {
        const x = v[id], at = `${what} at ${w}px: `;
        assert.deepEqual(x.closed.more, { tag: "BUTTON", type: "button", tab: 0, disabled: false, expanded: "false", label }, at + "closed, a button that Tab reaches, aria-expanded false" + show);
        assert.ok(x.closed.moreShown && !x.closed.restShown && !x.closed.lessShown && x.closed.afterFirstPart, at + "closed, the control follows the first part and the rest is hidden" + show);
        assert.ok(x.keys.focused && x.keys.enterLeft && x.keys.spaceLeft, at + "it takes focus and Enter and Space are left to the button" + show);
        assert.deepEqual(x.open.less, { tag: "BUTTON", type: "button", tab: 0, disabled: false, expanded: "true", label: "Show less" }, at + "open, Show less, aria-expanded true" + show);
        assert.ok(!x.open.moreShown && x.open.lessShown && x.open.lessLast && x.open.afterLastLine && x.open.above === 0, at + "Show less sits after the last line and no control is above the opened text" + show);
        assert.ok(x.open.focus, at + "Show less has focus once opened" + show);
        assert.ok(x.atFoot.lessInView, at + "Show less is pressed where it stands" + show);
        assert.ok(x.after.moreShown && !x.after.restShown && x.after.moreInView && x.after.focus, at + "closed again, its control is fully in view and has focus" + show);
      }
      // Opened, the whole body takes the place of the folded part (D-373-1), so where "Show more" lands after closing is the
      // browser's to say and differs by width; what the app decides is fixed: it scrolls when, and only when, the control it
      // finds right after the fold flips is not fully clear of the header and the composer.
      assert.ok(v[79].open.restTaller, `${w}px: the tall post's opened body is taller than the screen` + show);
      for (const id of [76, 78, 79]) assert.ok(v[id].after.moved === v[id].after.needed, `${w}px: post ${id} scrolls when its Show more is not in view, and only then` + show);
      assert.ok(!v[78].after.needed, `${w}px: the code excerpt's control is already in view, so nothing scrolls` + show);
      scrolled ||= [76, 79].some(id => v[id].after.needed);
    }
    assert.ok(scrolled, "a long post's Show more, brought into view by Show less, is scrolled to in one case at least");
    console.log("ok   headless Chrome: at 390px and 1280px a long post and a code excerpt open with Show less after their last line, and Show less brings Show more into view, scrolling only when it is not");
    // Spacing (Amendment 2026-12-07 (20)): section headings, day lines and channel entries at 1280px and 390px, and an
    // entry's text cut at three lines in a channel 560px wide or more (700px, where the list fills the window).
    for (const [w, hash] of [[1280, "needs"], [390, "needs"], [700, "needs"], [1280, "w/flaky-tests/topic/50"], [390, "w/flaky-tests/topic/50"], [1280, "w/identities"], [390, "w/identities"]]) {
      const o = await dump(`${base}/spacing.html?w=${w}&hash=${encodeURIComponent(hash)}`);
      const m = /<pre id="result">([\s\S]*?)<\/pre>/.exec(o);
      assert.ok(m && m[1], `${hash} at ${w}px: the spacing harness wrote a result`);
      const v = JSON.parse(m[1].replace(/&quot;/g, '"').replace(/&amp;/g, "&").replace(/&lt;/g, "<").replace(/&gt;/g, ">")), at = `${hash} at ${w}px: `, show = " " + m[1];
      assert.ok(!v.error, at + v.error + show);
      if (w >= 900) assert.deepEqual(v.left.map(h => h.text), ["Channels", "Direct", "Yard"], at + "the left column's headings" + show);
      else assert.equal(v.left.length, 0, at + "the left column is a row of chips, with no headings" + show);
      if (hash === "needs") assert.deepEqual(v.list.map(h => h.text), ["Yours, nothing needed", "Muted"], at + "the list's headings" + show);
      for (const h of v.left.concat(v.list)) {
        assert.deepEqual([h.size, h.weight, h.color], ["13px", "600", v.quietColor], at + `"${h.text}" is 13px, weight 600, in the quiet colour` + show);
        assert.deepEqual([h.above, h.below], [14, 6], at + `"${h.text}" has 14px above and 6px below` + show);
      }
      if (hash.includes("/topic/")) {
        assert.equal(v.days.length, 2, at + "the thread has two day lines" + show);
        for (const d of v.days) {
          assert.equal(d.size, "12px", at + "a day line is 12px" + show);
          for (const side of [d.before, d.after]) assert.ok(side.line === "1px" && side.style === "solid" && side.w > 20, at + "a hairline each side of a day line" + show);
          assert.equal(d.below, 4, at + "4px below a day line" + show);
        }
        assert.equal(v.synth.eventToDay, 14, at + "14px between an event line and the day line after it" + show);
        assert.equal(v.synth.dayToCont, 4, at + "a post continuing its writer's, right after a day line, is 4px below it" + show);
        assert.equal(v.days[1].above, 14, at + "14px between a post and the day line after it" + show);
      }
      if (hash === "w/identities" || (w >= 900 && hash.includes("/topic/"))) {
        assert.ok(v.chat.length >= 3, at + "the channel holds chat entries" + show);
        for (const e of v.chat) {
          assert.deepEqual(e.padding, ["10px", "10px"], at + "10px above and below an entry" + show);
          assert.ok(e.text > 0 && e.textShown, at + "an entry shows its root text" + show);
          assert.ok(e.markShown, at + "an entry shows its mark" + show);
          assert.equal(e.size, "15px", at + "an entry's root text is 15px" + show);
          assert.deepEqual(e.mark, [34, 34], at + "an entry's mark is 34px" + show);
          assert.equal(e.clamp, e.owed ? "none" : "8", at + "an entry's root is cut at eight lines, never where the owner owes" + show);
          if (!e.owed) assert.ok(e.long.cut && Math.abs(e.long.lines - 8) < 0.05, at + "a long root is cut at eight lines, not three or two" + show);
        }
      }
      if (hash === "needs") {   // a channel on its own draws chat entries, checked above
        assert.ok(v.entries.length >= 3, at + "the list holds entries" + show);
        const lines = hash === "needs" && w === 700 ? 3 : 2;
        assert.ok(w !== 700 || v.listWidth >= 560, at + "the channel is 560px wide or more" + show);
        assert.ok(w === 700 || v.listWidth < 560, at + "the channel is under 560px wide" + show);
        for (const e of v.entries) {
          assert.deepEqual([e.above, e.below], [10, 10], at + "10px above an entry's first line and below its last" + show);
          assert.equal(e.size, "15px", at + "an entry's root text is 15px" + show);
          assert.deepEqual(e.mark, [34, 34], at + "an entry's mark is 34px" + show);
          assert.ok(e.clamp === String(lines) && e.lines <= lines + 0.05, at + `an entry's text is cut at ${lines} lines` + show);
        }
        if (lines === 2 && hash === "needs") assert.ok(v.entries.some(e => e.cut && Math.abs(e.lines - 2) < 0.05), at + "a long entry's text is cut at two lines" + show);
      }
    }
    console.log("ok   headless Chrome: at 1280px and 390px section headings are 13px, weight 600 and quiet, with 14px above and 6px below; a day line is 12px with a hairline each side, 14px above and 4px below; a channel entry has 10px above and below and its 15px text cut at two lines, and at three in a channel 560px wide or more");
    // The thread beside its channel (Amendment 2026-12-07 (20); Amendment 2026-12-09 (23)): at 1440px, 1000px and 390px.
    for (const w of [1440, 1000, 390]) {
      const o = await dump(`${base}/cards.html?w=${w}`);
      const m = /<pre id="result">([\s\S]*?)<\/pre>/.exec(o);
      assert.ok(m && m[1], `${w}px: the cards harness wrote a result`);
      const v = JSON.parse(m[1].replace(/&quot;/g, '"').replace(/&amp;/g, "&").replace(/&lt;/g, "<").replace(/&gt;/g, ">")), at = `${w}px: `, show = " " + m[1];
      assert.ok(!v.error, at + v.error + show);
      const near = (a, b, what) => assert.ok(Math.abs(a - b) <= 1, at + what + `: ${a}, not ${b}` + show);
      if (w === 390) {
        assert.ok(!v.alone.hNav.shown && !v.open.hNav.shown && !v.open.hThread.shown, at + "no handles" + show);
        assert.ok(!v.open.soloShown && !v.open.closeShown, at + "no Expand or Close: Back closes the thread" + show);
        assert.ok(!v.open.list && v.open.thread.left === 0 && v.open.thread.width >= 375, at + "the thread covers the screen, less a classic scrollbar" + show);
        continue;
      }
      // The channel alone fills the window beside the left column, its entries and its box in one column of at most 860px, centred.
      assert.equal(v.alone.layout, "", at + "no thread open" + show);
      assert.ok(!v.alone.list && !v.alone.hThread.shown, at + "no second card and no thread handle" + show);
      near(v.alone.thread.left, v.alone.nav.right + 8, "the channel starts at the left column's handle");
      near(v.alone.thread.right, w, "the channel fills the window");
      assert.deepEqual([v.alone.hNav.role, v.alone.hNav.width, v.alone.hNav.cursor], ["separator", 8, "col-resize"], at + "the left column's handle is a separator 8px wide" + show);
      const mid = (v.alone.thread.left + v.alone.thread.right) / 2, entries = v.alone.entries;
      assert.ok(entries.length >= 3, at + "the channel holds entries" + show);
      for (const e of entries) {
        assert.ok(e.width <= 860, at + "an entry is at most 860px wide" + show);
        assert.ok(Math.abs((e.left + e.right) / 2 - mid) <= 12, at + "the entries are centred in the channel" + show);
      }
      if (w === 1440) assert.ok(entries[0].width >= 820, at + "the column is the full 860px, less its entry's padding, at 1440px" + show);
      assert.ok(v.alone.box && Math.abs(v.alone.box.left - entries[0].left) <= 16 && Math.abs(v.alone.box.right - entries[0].right) <= 16, at + "the box is as wide as the entries' column" + show);
      if (w === 1000) {   // 216px + 8px + 320px + 8px + 460px do not fit: the thread covers the channel, the left column stays
        assert.equal(v.open.layout, "cover", at + show);
        assert.ok(!v.open.list && !v.open.hThread.shown, at + "the channel is covered" + show);
        near(v.open.thread.left, v.open.nav.right + 8, "the thread starts at the left column's handle");
        near(v.open.thread.right, 1000, "the thread takes the rest");
        assert.ok(v.open.hNav.shown, at + "the left column stays, with its handle" + show);
        continue;
      }
      // A thread opened: the second card, 560px wide at first; the channel's card takes the rest; the entry is marked.
      assert.equal(v.open.layout, "two", at + show);
      assert.equal(v.open.thread.width, 560, at + "the thread's card is 560px at first" + show);
      near(v.open.thread.right, w, "the thread's card ends at the window's edge");
      assert.ok(v.open.list && v.open.list.left === v.open.nav.right + 8 && v.open.list.right === v.open.thread.left - 8, at + "the channel's card takes the rest" + show);
      assert.ok(v.open.current, at + "the opened entry is marked" + show);
      assert.deepEqual([v.open.hThread.role, v.open.hThread.now, v.open.hThread.min, v.open.hThread.max], ["separator", 560, 460, w - 216 - 16 - 320], at + "the thread's handle is a separator with its values" + show);
      assert.deepEqual([v.open.hNav.now, v.open.hNav.min, v.open.hNav.max], [216, 180, 340], at + "the left column's handle has its values" + show);
      assert.deepEqual([v.open.solo, v.open.close], ["Expand thread", "Close thread"], at + "Expand and Close in the thread's header, by name" + show);
      // Dragging: wider by 200px; then as narrow as it goes, 460px; then as wide as leaves the channel 320px; the left column to its greatest.
      assert.equal(v.dragWider.thread.width, 760, at + "dragging the thread's handle 200px left widens the thread by 200px" + show);
      assert.equal(v.dragNarrow.thread.width, 460, at + "dragging cannot make the thread narrower than 460px" + show);
      assert.equal(v.dragWidest.list.width, 320, at + "dragging cannot make the channel narrower than 320px" + show);
      assert.equal(v.dragNav.nav.width, 340, at + "dragging the left column stops at 340px" + show);
      // Keys: Home takes each to its least width; the arrows move by 16px; End to the greatest, and no further.
      assert.deepEqual([v.keys.nav.width, v.keys.thread.width, v.keys.hThread.now], [180, 492, 492], at + "Home, and the left arrow twice on the thread's handle" + show);
      assert.equal(v.navEnd.nav.width, 340, at + "End, and the right arrow past it" + show);
      // Kept after a reload.
      assert.deepEqual([v.reloaded.nav.width, v.reloaded.thread.width], [324, 492], at + "each width is kept after a reload" + show);
      // Expand: the channel's card hidden, the thread beside the left column, centred at the channel's reading width.
      assert.equal(v.solo.layout, "solo", at + show);
      assert.ok(!v.solo.list && !v.solo.hThread.shown, at + "Expand hides the channel's card" + show);
      near(v.solo.thread.left, v.solo.nav.right + 8, "the thread takes the width beside the left column");
      assert.ok(v.solo.column <= 860 && Math.abs(v.solo.padLeft - v.solo.padRight) <= 16, at + "the thread is centred at 860px" + show);
      assert.equal(v.solo.solo, "Collapse thread", at + "the button then reads Collapse thread" + show);
      assert.equal(v.solo.focused, "Collapse thread", at + "focus stays on it" + show);
      assert.ok(v.solo.hash.endsWith("?solo=1"), at + "the address keeps it" + show);
      assert.ok(v.collapsed.layout === "two" && v.collapsed.list && v.collapsed.thread.width === 492 && v.collapsed.solo === "Expand thread", at + "Collapse thread puts the channel back at its kept width" + show);
      assert.ok(v.soloReload.layout === "solo" && !v.soloReload.list && v.soloReload.solo === "Collapse thread", at + "?solo=1 restores it after a reload" + show);
      assert.ok(v.closed.layout === "" && /^#w\/identities$/.test(v.closed.hash), at + "Close closes the thread, and the channel takes the window" + show);
      assert.ok(v.another.layout === "two" && v.another.list && !v.another.hash.includes("solo"), at + "another thread opens beside the channel" + show);
    }
    console.log("ok   headless Chrome: at 1440px a channel alone fills the window in a centred column of at most 860px; a thread opens as a second card 560px wide; both handles drag and take their keys within their limits and the widths are kept; Expand shows the thread by itself centred at 860px and Collapse thread puts the channel back; ?solo=1 restores it; Close closes; at 1000px the thread covers the channel; at 390px nothing changes");
    // The confirm card at 390px (ticket 34).
    {
      const o = await dump(`${base}/confirm.html`), m = /<pre id="result">([\s\S]*?)<\/pre>/.exec(o);
      assert.ok(m && m[1], "the confirm harness wrote a result");
      const v = JSON.parse(m[1].replace(/&quot;/g, '"').replace(/&amp;/g, "&").replace(/&lt;/g, "<").replace(/&gt;/g, ">")), show = " " + m[1];
      assert.ok(!v.error, v.error + show);
      assert.deepEqual(v.parts, ["asked", "said md", "kv", "linkrow"], "what was asked leads, then the words, the facts and the buttons" + show);
      assert.deepEqual(v.facts, ["Covers", "Lasts", "Recorded by"], show);
      assert.ok(v.card.left >= 0 && v.card.right <= 390, "the card is inside the 390px page" + show);
      assert.deepEqual(v.buttons.map(b => b.label), ["Confirm", "Not what I said"], show);
      for (const b of v.buttons) assert.ok(b.h >= 44 && b.left >= 0 && b.right <= 390, "each button is 44px tall and inside the page" + show);
      assert.match(v.edge, /inset/, "the card waiting on the owner is edged" + show);
      assert.ok(v.page.scroll <= v.page.client, "the page does not scroll sideways" + show);
      assert.ok(v.confirm.open && !v.confirm.covered, "Confirm opens its sheet and nothing covers it" + show);
      assert.ok(v.retract.open && !v.retract.covered && v.retractAction === "D-131-1", "Not what I said opens its sheet and nothing covers it" + show);
      assert.notEqual(v.retract.body, v.confirm.body, "the two buttons open different sheets" + show);
    }
    console.log("ok   headless Chrome: at 390px the confirm card leads with what was asked, then the words, what it covers, its life and who recorded it, inside the page, with Confirm and Not what I said at 44px; Confirm opens its sheet");
    // Settings at 390px and 1280px (ticket 47).
    for (const w of [390, 1280]) {
      const o = await dump(`${base}/settings.html?w=${w}`), m = /<pre id="result">([\s\S]*?)<\/pre>/.exec(o);
      assert.ok(m && m[1], `${w}px: the settings harness wrote a result`);
      const v = JSON.parse(m[1].replace(/&quot;/g, '"').replace(/&amp;/g, "&").replace(/&lt;/g, "<").replace(/&gt;/g, ">")), at = `${w}px: `, show = " " + m[1];
      assert.ok(!v.error, at + v.error + show);
      assert.deepEqual(v.groups, ["This device and your others", "What you see", "How Yard runs", "The record", "Stopping things"], at + show);
      assert.equal(v.footLast, "sfoot", at + "the foot is last" + show);
      assert.ok(v.inPage && v.page.scroll <= v.page.client, at + "every group is inside the page, which does not scroll sideways" + show);
      assert.ok(v.rowH >= 44, at + "each row is at least 44px tall" + show);
      if (w < 900) {
        assert.deepEqual(v.gears, ["gear top"], at + "one gear, at the top of home" + show);
        assert.ok(v.gearAt.top <= 12 && v.gearAt.left <= 12, at + "the gear leads the top of home" + show);
      } else {
        assert.deepEqual(v.gears, ["gear low"], at + "one gear, at the foot of the left column" + show);
        assert.ok(v.gearAt.bottomGap <= 24, at + "the gear is at the foot of the left column" + show);
      }
      assert.ok(v.models.back && v.models.rows > 0, at + "a row opens its screen, with a way back" + show);
      assert.ok(v.sheet, at + "Restart the workers opens the sheet it has today" + show);
      assert.deepEqual(v.red, ["stop-lane", "restart-workers"], at + "the last two stopping controls are red" + show);
    }
    console.log("ok   headless Chrome: at 390px and 1280px #settings opens Settings with its five groups and the foot inside the page; the gear is at the top of home under 900px and at the foot of the left column from 900px; a row opens its screen; Restart the workers opens its sheet");
    // A channel's entry draws its root as Markdown, cut and whole, outside its button, at both widths (t-491).
    for (const w of [390, 1280]) {
      const o = await dump(`${base}/entry.html?w=${w}`), m = /<pre id="result">([\s\S]*?)<\/pre>/.exec(o);
      assert.ok(m, `${w}px: the entry harness wrote a result`);
      const v = JSON.parse(m[1].replace(/&quot;/g, '"').replace(/&amp;/g, "&").replace(/&lt;/g, "<").replace(/&gt;/g, ">")), at = `${w}px: `, show = " " + m[1];
      assert.ok(!v.error, at + v.error + show);
      for (const k of ["cut", "whole"]) {
        const e = v[k];
        assert.ok(Number(e.strong) >= 700 && e.li === "list-item" && e.quote === "3px" && e.code && e.link, `${at}the ${k} root draws bold, a list, a quote, code and a link` + show);
        assert.ok(e.inPage, `${at}the ${k} root ends inside the page` + show);
        assert.equal(e.blocky, 0, `${at}no button in an entry holds a block or a link` + show);
      }
      assert.notEqual(v.cut.ends, "…", at + "a cut entry ends with no …" + show);
      assert.equal(v.cut.more, "Show more", at + "a cut entry has Show more" + show);
      assert.equal(v.whole.more, "Show less", at + show);
      assert.equal(v.opened, "#w/identities/topic/85", at + "a press on the text opens the thread" + show);
      assert.equal(v.linked, "#general", at + "a press on a link follows the link, not the thread" + show);
    }
    console.log("ok   headless Chrome: at 390px and 1280px a channel's entry draws its root as Markdown, cut and whole, no button holds a block or link, the text opens the thread and a link in it its own place");
    // Quoting a part of a post at both widths (Amendment 2026-12-07 (17)).
    for (const w of [390, 1280]) {
      const o = await dump(`${base}/quote.html?w=${w}`);
      const m = /<pre id="result">([\s\S]*?)<\/pre>/.exec(o);
      assert.ok(m, `${w}px: the quote harness wrote a result`);
      const v = JSON.parse(m[1].replace(/&quot;/g, '"').replace(/&amp;/g, "&").replace(/&lt;/g, "<").replace(/&gt;/g, ">")), at = `${w}px: `, show = " " + m[1];
      assert.ok(!v.error, at + v.error + show);
      assert.equal(v.one.label, "Quote");
      assert.ok(v.one.inPage, at + "Quote is on the page" + show);
      if (w < 900) assert.ok(v.one.below, at + "Quote sits below the selection" + show);
      else assert.ok(v.one.above, at + "Quote sits above the selection" + show);
      assert.ok(v.two.hidden, at + "a selection over two posts shows no Quote" + show);
      assert.match(v.quoted.value, /^> [^\n]+\n\n$/, at + "the text is a > line and an empty line" + show);
      assert.ok(v.quoted.box && /^Replying to Design: /.test(v.quoted.replying) && v.quoted.selection === "" && v.quoted.hidden, at + "the box has focus, the reply answers the post, the selection is cleared" + show);
      if (w >= 900) {
        assert.ok(v.menu.open && !v.menu.dialog && v.menu.acts.join() === "Quote,Reply,Copy text,Copy link", at + "the menu key offers Quote" + show);
        assert.ok(v.second.value.startsWith(v.quoted.value) && /\n\n> [^\n]+\n\n$/.test(v.second.value) && v.second.box && /^Replying to Flywheel: /.test(v.second.replying), at + "a second quote goes after the first and the reply answers it" + show);
      }
    }
    console.log("ok   headless Chrome: at 390px and 1280px a question's options draw their prose inset under the label, the recommendation opens the recommended option, no For or Against label shows, and an answered card is one row until Show");
    console.log("ok   headless Chrome: at 390px and 1280px All threads over 45 threads shows 20, then 40, then 45 after two presses of Show older, which is then gone");
    console.log("ok   headless Chrome: text selected in a post shows Quote below it at 390px and above it at 1280px, none over two posts; Quote writes it into the box, and the menu key offers it from 900px");
    // The box at both widths: the text and Send, no role control or chip; @ opens the roles above it (Amendment 2026-12-07 (17)).
    for (const w of [390, 1280]) {
      for (const [what, hash, holder, direct] of [["a reply", "needs/topic/10", "Message, or @ a role"], ["a new thread", "needs/new/thread", "Message, # a channel, or @ a role"],
        ["Direct", "dm/coordinator", "Message, or @ a role", "coordinator"], ["a Direct thread", "dm/coordinator/topic/90", "Message, or @ a role", "coordinator"]]) {
        const role = direct || "design";
        const o = await dump(`${base}/box.html?w=${w}&hash=${encodeURIComponent(hash)}&role=${role}`);
        const m = /<pre id="result">([\s\S]*?)<\/pre>/.exec(o);
        assert.ok(m, `${what} at ${w}px: the box harness wrote a result`);
        const v = JSON.parse(m[1].replace(/&quot;/g, '"').replace(/&amp;/g, "&").replace(/&lt;/g, "<").replace(/&gt;/g, ">")), at = `${what} at ${w}px: `, show = " " + m[1];
        assert.ok(!v.error, at + v.error + show);
        assert.deepEqual(v.controls, ["Attach", "Send"], at + "the box holds Attach, the text and Send" + show);
        assert.equal(v.chips, 0, at + "no role control or chip" + show);
        assert.equal(v.placeholder, holder, at + show);
        assert.ok(v.panel.shown && v.panel.above, at + "@ opens the roles above the box" + show);
        assert.ok(v.panel.left >= 0 && v.panel.right <= v.panel.width && v.panel.scroll <= v.panel.width, at + "inside the page" + show);
        assert.ok(v.panel.copy.every(c => c === "Copy") && v.panel.copy.length === v.panel.rows.length, at + "each row ends in Copy" + show);
        assert.ok(v.direct.found && !v.direct.plus, at + "\"Direct\" has no +" + show);
        const LINE = "For another role, start a thread in a channel.";
        if (direct) {
          // A Direct box (Amendment 2026-12-09 (24)): its own role only, the line under it, and the line alone for another.
          assert.deepEqual(v.panel.rows, [direct], at + "the thread's role only" + show);
          assert.ok(v.panel.note && v.panel.note.text === LINE && v.panel.note.shown && v.panel.note.under && !v.panel.note.control, at + "the line of text is under the role" + show);
          assert.ok(v.other.rows === 1 && v.other.note === LINE && v.other.shown && v.other.reach === 0, at + "letters of another role show the line alone, with nothing to press" + show);
        } else {
          assert.deepEqual(v.panel.rows, ["surveyor", "flywheel", "switchyard", "coordinator", "design"], at + "every role" + show);
          assert.equal(v.panel.note, null, at + show);
        }
        assert.ok(v.after.text.endsWith(`@${role} `) && !v.after.panel, at + `a press writes @${role} and closes the panel` + show);
      }
    }
    // Files (ticket 44): images within the post and 360px, their space reserved from width and height, loaded lazily and
    // opened full size in a new tab; a file row to the viewer; the box's files each named with a remove control, a
    // refused one saying why, at both widths.
    for (const w of [390, 1280]) {
      for (const [what, hash] of [["the reply box", "needs/topic/10"], ["the new-thread box", "needs/new/thread"]]) {
        const o = await dump(`${base}/files.html?w=${w}&hash=${encodeURIComponent(hash)}`);
        const m = /<pre id="result">([\s\S]*?)<\/pre>/.exec(o);
        assert.ok(m && m[1], `${what} at ${w}px: the files harness wrote a result`);
        const v = JSON.parse(m[1].replace(/&quot;/g, '"').replace(/&amp;/g, "&").replace(/&lt;/g, "<").replace(/&gt;/g, ">")), at = `${what} at ${w}px: `, show = " " + m[1];
        assert.ok(!v.error, at + v.error + show);
        if (v.images) {   // a post is in the reply page only
          assert.equal(v.images.length, 3, at + show);
          for (const i of v.images) {
            assert.ok(i.h <= 360.5 && i.left >= i.textLeft - 1 && i.right <= i.postRight + 1, at + "an image is at most 360px tall and inside the post" + show);
            assert.ok(i.h > 0 && Math.abs(i.w / i.h - i.ratio) < 0.02, at + "its box keeps the image's own shape, loaded or not" + show);
            assert.ok(i.lazy === "lazy" && i.full && i.tab === "_blank", at + "it loads near the screen and opens at full size in a new tab" + show);
          }
          assert.ok(v.row.href === "files/4" && v.row.tab === "_blank" && /rollout-plan\.pdf/.test(v.row.text) && v.row.right <= v.row.width, at + "a PDF is a row that opens the viewer in a new tab" + show);
        } else assert.ok(!v.row, at + show);
        // A file, a photo and a pasted image are each attached, with their names and a remove control inside the box.
        assert.deepEqual(v.attached.map(k => k.name), ["a-screenshot-with-a-name-far-too-long-for-one-line-of-the-box-at-any-width.txt", "photo.jpg", "pasted.png"], at + "attached in the order given" + show);
        for (const k of v.attached) assert.ok(k.shown && k.inside && k.remove === `Remove ${k.name}` && k.why === null, at + "each file shows its name and a remove control inside the box, with no refusal" + show);
        assert.equal(v.pastePrevented, true, at + "a pasted image is taken by the box" + show);
        assert.deepEqual(v.afterRemove, ["a-screenshot-with-a-name-far-too-long-for-one-line-of-the-box-at-any-width.txt", "pasted.png"], at + "a press on remove takes that file off" + show);
        assert.equal(v.pastePrevented2, true, at + show);
        for (const r of v.refused) assert.ok(r.shown && r.inside && r.why === "not attached: a post takes at most 10 files" && r.whyShown, at + "a refused file says why" + show);
        assert.equal(v.left, 12, at + "ten kept and the two refused" + show);
        assert.ok(v.page.scroll <= v.page.client, at + "the page does not scroll sideways" + show);
      }
    }
    console.log("ok   headless Chrome: at 390px and 1280px a post's images sit inside the post at most 360px tall, keep their space before loading, load lazily and open full size; a PDF is a row to the viewer; the box shows each file with its name and a remove control and says why a picked or pasted eleventh is refused");
    // The box grows from two lines to eight and then scrolls; a post that arrives while it has focus leaves it as it was.
    for (const w of [390, 1280]) {
      for (const [what, hash, f] of [["a thread", "needs/topic/70", "/fixtures/threads/70.json"], ["Direct", "dm/coordinator", "/fixtures/direct/coordinator.json"]]) {
        for (const k of Object.keys(added)) delete added[k];
        older.clear();
        const o = await dump(`${base}/typing.html?w=${w}&hash=${encodeURIComponent(hash)}&f=${encodeURIComponent(f)}`);
        const m = /<pre id="result">([\s\S]*?)<\/pre>/.exec(o);
        assert.ok(m && m[1], `${what} at ${w}px: the typing harness wrote a result`);
        const v = JSON.parse(m[1].replace(/&quot;/g, '"').replace(/&amp;/g, "&").replace(/&lt;/g, "<").replace(/&gt;/g, ">")), at = `${what} at ${w}px: `, show = " " + m[1];
        assert.ok(!v.error, at + v.error + show);
        for (const [n, want, scrolls] of [[1, 2, false], [5, 5, false], [12, 8, true]]) {
          const h = v.heights[n];
          assert.ok(Math.abs(h.lines - want) < 0.1, at + `${n} lines of text make a box ${want} lines high` + show);
          assert.equal(h.scrolls, scrolls, at + `the box with ${n} lines ${scrolls ? "scrolls" : "does not scroll"}` + show);
          assert.ok(Math.abs(h.moved) <= 1, at + `the posts stay where they were as the box takes ${n} lines` + show);
        }
        if (v.reopened) assert.ok(Math.abs(v.reopened.lines - 5) < 0.1, at + "a five-line draft reopened from the list fills a box five lines high" + show);
        assert.ok(v.arrived.same && v.arrived.focused, at + "the post is drawn and the box keeps its focus" + show);
        assert.deepEqual([v.arrived.value, v.arrived.start, v.arrived.end, v.arrived.dir], ["half a thought\nand the rest of it", 5, 12, "forward"], at + "the text, cursor and selection are as they were" + show);
      }
    }
    console.log("ok   headless Chrome: at 390px and 1280px the box of a thread and of Direct grows from two lines to eight and then scrolls, the posts staying put; a post that arrives while it has focus leaves its text, cursor and selection as they were");
    console.log("ok   headless Chrome: at 2400px a thread's header, posts, day lines, owed question and box share one centred 1,000px column, and at 1280px the pane less 28px a side; an event line starts at the posts' text");
    console.log("ok   headless Chrome: at 390px and 1280px a reply, a new thread and Direct hold Attach, the text and Send with no role control or chip, and @ opens the roles above the box");
    console.log("ok   headless Chrome: at 390px and 1280px the bar is one row (Back or the place, a 120-byte title cut to one line, six members' marks, ⋯) with no rule or outlined control and a shadow only once scrolled; the title shows the whole title until pressed again, Escape or a scroll; the marks name every member on focus and list them on a press; ⋯ opens the thread's actions; a focused post opens its sheet at 390px and its menu at 1280px by the menu key and Shift+F10");
    console.log("ok   headless Chrome: a thread, a thread in Direct and a Direct page open at the newest post and follow it at 390px and 1280px; scrolled up, New messages shows and goes to the newest");
    console.log("ok   headless Chrome: scrolled up in a thread and a Direct page at 390px and 1280px, a row added at the top, the bottom row removed or a row above growing leaves the first row on screen in place");
    console.log("ok   headless Chrome: the activity indicator pulses while a role works, is a filled dot under reduced motion, and a ring while roles hold the post");
    console.log("ok   headless Chrome: no request leaves the origin; the wide table and code scroll inside the post at 390px");
    console.log("ok   headless Chrome: at 390px a card's detail is closed under Show the detail, fixed-width, and scrolls inside the post");
    // Real keys (D-362-1): Tab reaches each control, Enter and Space open and close it, sent as trusted key events over the DevTools protocol.
    {
      const page = await openPage(port);   // its own context on the run's Chrome
      try {
        const ws = new WebSocket(page.url);
        await new Promise((res, rej) => { ws.onopen = res; ws.onerror = () => rej(new Error("DevTools socket failed")); });
        let n = 0; const waiting = new Map();
        ws.onmessage = ev => { const m = JSON.parse(ev.data); if (m.id && waiting.has(m.id)) { waiting.get(m.id)(m); waiting.delete(m.id); } };
        const send = (method, params = {}) => new Promise(res => { const id = ++n; waiting.set(id, res); ws.send(JSON.stringify({ id, method, params })); });
        const ev = async expr => { const r = await send("Runtime.evaluate", { expression: expr, returnByValue: true }); if (r.result.exceptionDetails) throw new Error(JSON.stringify(r.result.exceptionDetails)); return r.result.result.value; };
        const press = async (key, code, text) => { for (const type of ["keyDown", "keyUp"]) await send("Input.dispatchKeyEvent", { type, key, code, ...(type === "keyDown" && text ? { text } : {}) }); };
        const until = (expr, what) => waitFor(what, () => ev(expr));
        await send("Emulation.setDeviceMetricsOverride", { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
        await send("Page.enable");
        await send("Page.navigate", { url: `${base}/index.html?fixtures=1#needs/topic/75` });
        await until(`!!document.querySelector("#post-76 .fold") && !!document.querySelector("#post-78 .fold")`, "the posts");
        for (const id of [76, 78]) {
          const q = `document.querySelector("#post-${id} .fold")`, more = `${q}.querySelector('[data-fold-to="open"]')`, less = `${q}.querySelector('[data-fold-to="close"]')`;
          const state = `(() => { const m = ${more}, l = ${less}; return { active: document.activeElement === m ? "more" : document.activeElement === l ? "less" : "other", more: m.getAttribute("aria-expanded"), less: l.getAttribute("aria-expanded"), open: !${q}.querySelector(".foldrest").hidden }; })()`;
          // Start from the post's own focus point and Tab forward until the control has focus.
          await ev(`(() => { const p = document.getElementById("post-${id}"); p.scrollIntoView({ block: "center" }); const f = p.matches("[tabindex]") ? p : p.querySelector("[tabindex]"); (f || p).focus(); })()`);
          let reached = false;
          for (let i = 0; i < 40 && !reached; i++) { reached = (await ev(state)).active === "more"; if (!reached) await press("Tab", "Tab"); }
          assert.ok(reached, `post ${id}: Tab reaches the closed control`);
          for (const [name, k, c, t] of [["Enter", "Enter", "Enter", "\r"], ["Space", " ", "Space", " "]]) {
            await press(k, c, t);
            let s = await ev(state);
            assert.ok(s.open && s.active === "less" && s.less === "true", `post ${id}: ${name} opens it and focus is on Show less ${JSON.stringify(s)}`);
            await press(k, c, t);
            s = await ev(state);
            assert.ok(!s.open && s.active === "more" && s.more === "false", `post ${id}: ${name} on Show less folds it and focus is on Show more ${JSON.stringify(s)}`);
          }
        }
        ws.close();
      } finally { await page.close(); }
      console.log("ok   headless Chrome: real Tab reaches Show more / the excerpt's control, and real Enter and Space open and close it");
    }
    // A post's actions (Amendment 2026-12-07 (20), D-389-1): a real pointer, real keys and a real long press, over the DevTools protocol.
    {
      const page = await openPage(port);   // its own context on the run's Chrome
      try {
        const ws = new WebSocket(page.url);
        await new Promise((res, rej) => { ws.onopen = res; ws.onerror = () => rej(new Error("DevTools socket failed")); });
        let n = 0; const waiting = new Map();
        ws.onmessage = ev => { const m = JSON.parse(ev.data); if (m.id && waiting.has(m.id)) { waiting.get(m.id)(m); waiting.delete(m.id); } };
        const send = (method, params = {}) => new Promise(res => { const id = ++n; waiting.set(id, res); ws.send(JSON.stringify({ id, method, params })); });
        const ev = async expr => { const r = await send("Runtime.evaluate", { expression: expr, returnByValue: true, awaitPromise: true }); if (r.result.exceptionDetails) throw new Error(JSON.stringify(r.result.exceptionDetails)); return r.result.result.value; };
        const until = (expr, what) => waitFor(what, () => ev(expr));
        const settle = async () => { const r = await ev(`new Promise(r => (${settled})(window, () => r(true), r))`); assert.equal(r, true, "the page settled"); };
        const MODS = { alt: 1, ctrl: 2, meta: 4, shift: 8 };
        const press = async (key, code, { text, mods = [], vk } = {}) => {
          const modifiers = mods.reduce((a, m) => a | MODS[m], 0);
          await send("Input.dispatchKeyEvent", { type: text ? "keyDown" : "rawKeyDown", key, code, modifiers, ...(text ? { text } : {}), ...(vk ? { windowsVirtualKeyCode: vk } : {}) });
          await send("Input.dispatchKeyEvent", { type: "keyUp", key, code, modifiers, ...(vk ? { windowsVirtualKeyCode: vk } : {}) });
        };
        const mouse = (type, x, y, button = "none") => send("Input.dispatchMouseEvent", { type, x, y, button, clickCount: button === "none" ? 0 : 1, buttons: button === "right" ? 2 : button === "left" ? 1 : 0 });
        const click = async (x, y, button = "left") => { await mouse("mouseMoved", x, y); await mouse("mousePressed", x, y, button); await mouse("mouseReleased", x, y, button); };
        const rect = sel => ev(`(() => { const e = document.querySelector(${JSON.stringify(sel)}); if (!e) return null; const r = e.getBoundingClientRect(); return { left: r.left, top: r.top, right: r.right, bottom: r.bottom, x: r.left + r.width / 2, y: r.top + r.height / 2 }; })()`);
        const menu = () => ev(`(() => { const m = document.getElementById("pmenu"), r = m.getBoundingClientRect(); return { open: !m.hidden, left: r.left, top: r.top, right: r.right, bottom: r.bottom,
          rows: [...m.querySelectorAll('[role="menuitem"]')].map(b => [b.querySelector(".ml").textContent, (b.querySelector("kbd") || {}).textContent || "", !!b.querySelector("svg")]),
          focus: document.activeElement && document.activeElement.closest && document.activeElement.closest("#pmenu") ? document.activeElement.querySelector(".ml").textContent : null,
          active: document.activeElement && document.activeElement.id, dialog: document.getElementById("sheet").open }; })()`);
        // The page picks the shortcut's key from the browser's platform, so the test sets it and never reads the host's.
        const open = async (hash, w, h = 800, mobile = false, platform = "Linux x86_64") => {
          await send("Emulation.setUserAgentOverride", { userAgent: "Mozilla/5.0 (X11; Linux x86_64) Chrome", platform });
          await send("Emulation.setDeviceMetricsOverride", { width: w, height: h, deviceScaleFactor: 1, mobile });
          await send("Emulation.setTouchEmulationEnabled", { enabled: mobile, maxTouchPoints: mobile ? 1 : 0 });
          await send("Page.navigate", { url: "about:blank" });
          await until(`location.href === "about:blank"`, "a blank page");
          await send("Page.navigate", { url: `${base}/index.html?fixtures=1${hash}` });
          await until(`!!document.getElementById("thread") && (!!document.querySelector("#posts .post") || /Could not load/.test(document.getElementById("thread").textContent))`, "the thread " + hash);
          // The clipboard is the page's to write; the test reads what was written. Every dialog opened is counted.
          await ev(`window.copied = []; Object.defineProperty(navigator.clipboard, "writeText", { value: t => { copied.push(t); return Promise.resolve(); } });
            window.dialogs = 0; const sm = HTMLDialogElement.prototype.showModal; HTMLDialogElement.prototype.showModal = function () { dialogs++; return sm.call(this); }; true`);
          await settle();
        };
        await send("Page.enable");

        // The browser opens on a non-Mac platform, so the copy row shows Ctrl+C.
        // 1280px: the bar on hover and on focus.
        await open("#needs/topic/10", 1280);
        await ev(`document.getElementById("post-14").scrollIntoView({ block: "center" }); true`);
        await settle();
        let p = await rect("#post-14");
        await mouse("mouseMoved", p.left + 200, p.y);
        const bar = sel => ev(`(() => { const p = document.querySelector(${JSON.stringify(sel)}), b = p.querySelector(".pbar"), r = b.getBoundingClientRect(), pr = p.getBoundingClientRect();
          return { shown: getComputedStyle(b).visibility === "visible" && r.width > 0, overTop: pr.top - r.top, rightGap: pr.right - r.right, tint: getComputedStyle(p).backgroundColor,
            buttons: [...b.querySelectorAll("button")].map(x => [x.getAttribute("aria-label"), x.title, !!x.querySelector("svg"), x.getBoundingClientRect().width > 0]) }; })()`);
        let b = await bar("#post-14");
        assert.ok(b.shown, "1280px: hovering a post shows its bar " + JSON.stringify(b));
        assert.ok(Math.abs(b.overTop - 14) <= 1 && Math.abs(b.rightGap) <= 1, "1280px: the bar is at the post's top right, over its top edge by 14px " + JSON.stringify(b));
        assert.deepEqual(b.buttons, ["Reply", "Copy text", "Copy link", "More actions"].map(l => [l, l, true, true]), "1280px: Reply, Copy text, Copy link and ⋯, each an icon with a tooltip and an accessible name");
        assert.notEqual(b.tint, "rgba(0, 0, 0, 0)", "1280px: the hovered post takes a tint");
        assert.equal((await bar("#post-12")).shown, false, "1280px: another post's bar stays hidden");
        await mouse("mouseMoved", 60, 780);
        assert.equal((await bar("#post-14")).shown, false, "1280px: the bar goes with the pointer");
        assert.equal((await bar("#post-14")).tint, "rgba(0, 0, 0, 0)", "1280px: and the tint");
        await ev(`document.getElementById("post-14").focus(); true`);
        b = await bar("#post-14");
        assert.ok(b.shown && b.tint !== "rgba(0, 0, 0, 0)", "1280px: focusing a post shows its bar and tint " + JSON.stringify(b));

        // A right click opens the menu at the pointer; the arrows, Home and End move through it; Enter acts.
        p = await rect("#post-14");
        await click(p.left + 240, p.y, "right");
        let m = await menu();
        assert.ok(m.open && !m.dialog, "1280px: a right click opens the menu, not a dialog " + JSON.stringify(m));
        assert.ok(Math.abs(m.left - (p.left + 240)) <= 1 && Math.abs(m.top - p.y) <= 1, "1280px: at the pointer " + JSON.stringify([m, p]));
        assert.deepEqual(m.rows, [["Reply", "R", true], ["Copy text", "Ctrl+C", true], ["Copy link", "", true]], "1280px, a non-Mac platform: with nothing selected, no Quote; each row an icon, a label and its key");
        assert.equal(m.focus, "Reply", "the first row has focus");
        const seq = [];
        for (const [k, c] of [["ArrowDown", "ArrowDown"], ["ArrowDown", "ArrowDown"], ["ArrowDown", "ArrowDown"], ["ArrowUp", "ArrowUp"], ["End", "End"], ["Home", "Home"]]) { await press(k, c); seq.push((await menu()).focus); }
        assert.deepEqual(seq, ["Copy text", "Copy link", "Reply", "Copy link", "Copy link", "Reply"], "the arrows move through the menu and wrap; Home and End go to its ends");
        await press("End", "End"); await press("Enter", "Enter", { text: "\r" });
        await until(`copied.length === 1`, "Copy link by Enter");
        assert.equal(await ev(`copied[0]`), `${base}/index.html?fixtures=1#inbox/topic/10/post/14`, "Enter on Copy link copies the post's address");
        m = await menu();
        assert.ok(!m.open && m.active === "post-14", "the menu closes and focus goes back to the post " + JSON.stringify(m));
        // Escape, a click outside and scrolling the thread close it.
        await click(p.left + 240, p.y, "right");
        await press("Escape", "Escape");
        m = await menu();
        assert.ok(!m.open && m.active === "post-14", "Escape closes it and gives focus back " + JSON.stringify(m));
        assert.equal(await ev(`location.hash`), "#needs/topic/10", "Escape leaves the thread open");
        await click(p.left + 240, p.y, "right");
        const other = await rect("#post-12 .who");
        await click(other.left + 4, other.y);
        assert.equal((await menu()).open, false, "a click outside closes it");
        await click(p.left + 240, p.y, "right");
        assert.equal((await menu()).open, true);
        await send("Input.dispatchMouseEvent", { type: "mouseWheel", x: p.left + 240, y: p.y, deltaX: 0, deltaY: -240 });
        await until(`document.getElementById("pmenu").hidden`, "scrolling to close the menu");
        // ⋯ opens it under ⋯, and closes it again; the menu key and Shift+F10 on a focused post open it there too.
        await ev(`document.getElementById("post-14").scrollIntoView({ block: "center" }); true`);
        await settle();
        p = await rect("#post-14");
        await mouse("mouseMoved", p.left + 200, p.y);
        const dots = await rect("#post-14 [data-pmenu]");
        await click(dots.x, dots.y);
        m = await menu();
        assert.ok(m.open && !m.dialog && m.top >= dots.bottom && Math.abs(m.right - dots.right) <= 1, "1280px: ⋯ opens the menu under it " + JSON.stringify([m, dots]));
        assert.equal(await ev(`document.querySelector("#post-14 [data-pmenu]").getAttribute("aria-expanded")`), "true");
        await click(dots.x, dots.y);
        assert.equal((await menu()).open, false, "⋯ again closes it");
        for (const [label, k, c, opts] of [["the menu key", "ContextMenu", "ContextMenu", { vk: 93 }], ["Shift+F10", "F10", "F10", { mods: ["shift"], vk: 121 }]]) {
          await ev(`document.getElementById("post-14").focus(); true`);
          const d = await rect("#post-14 [data-pmenu]");
          await press(k, c, opts);
          m = await menu();
          assert.ok(m.open && !m.dialog && m.top >= d.bottom && Math.abs(m.right - d.right) <= 1 && m.focus === "Reply", `1280px: ${label} opens the menu under ⋯ ` + JSON.stringify([m, d]));
          await press("Escape", "Escape");
        }
        // Q, R and Ctrl+C act in the menu (D-389-1); with the menu closed Ctrl+C on a focused post copies nothing of the page's.
        await ev(`document.getElementById("post-14").focus(); true`);
        await press("c", "KeyC", { mods: ["ctrl"], vk: 67 });
        assert.equal(await ev(`copied.length`), 1, "Ctrl+C with the menu closed is not the menu's");
        await press("ContextMenu", "ContextMenu", { vk: 93 });
        await press("c", "KeyC", { mods: ["ctrl"], vk: 67 });
        await until(`copied.length === 2`, "Ctrl+C in the menu");
        assert.equal(await ev(`copied[1]`), await ev(`document.querySelector("#post-14 .text").innerText.trim().length > 0 && copied[1]`), "Ctrl+C copies the post's text");
        assert.equal((await menu()).open, false);
        await ev(`document.getElementById("post-14").focus(); true`);
        await press("q", "KeyQ", { text: "q" });
        assert.equal(await ev(`document.getElementById("reply-text").value`), "", "Q with the menu closed does nothing");
        // A selection in the post: a right click on it offers Quote first, and Q quotes it.
        const sel = await ev(`(() => { const t = document.createTreeWalker(document.querySelector("#post-14 .text"), NodeFilter.SHOW_TEXT); let n; while ((n = t.nextNode())) if (n.data.trim().length > 12) break;
          const r = document.createRange(); r.setStart(n, 0); r.setEnd(n, 12); const s = getSelection(); s.removeAllRanges(); s.addRange(r); const b = r.getBoundingClientRect(); return { x: b.left + b.width / 2, y: b.top + b.height / 2, text: String(s) }; })()`);
        await click(sel.x, sel.y, "right");
        m = await menu();
        assert.deepEqual(m.rows.map(r => r[0] + " " + r[1]), ["Quote Q", "Reply R", "Copy text Ctrl+C", "Copy link "], "a right click on selected text offers Quote first " + JSON.stringify(m));
        await press("q", "KeyQ", { text: "q" });
        await until(`/^> /.test(document.getElementById("reply-text").value)`, "Q to quote");
        assert.equal(await ev(`document.getElementById("reply-text").value`), `> ${sel.text}\n\n`, "Q writes the selection into the box as a quote");
        assert.equal((await menu()).open, false);
        await ev(`(() => { const t = document.getElementById("reply-text"); t.value = ""; t.dispatchEvent(new Event("input", { bubbles: true })); return true; })()`);
        await ev(`document.getElementById("post-14").focus(); true`);
        await press("ContextMenu", "ContextMenu", { vk: 93 });
        await press("r", "KeyR", { text: "r" });
        await until(`/Replying to Design/.test(document.querySelector("#thread .ctop").textContent)`, "R to reply");
        m = await menu();
        assert.ok(!m.open && m.active === "reply-text", "R replies to the post and puts the cursor in the box " + JSON.stringify(m));
        // At each corner of the window the menu stays inside it.
        // A scroll closes the menu: the box's change from R settles first, and each Escape's refocus after.
        for (const [x, y] of [[2, 2], [1278, 2], [2, 798], [1278, 798]]) {
          await settle();
          await ev(`document.getElementById("post-14").dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: ${x}, clientY: ${y}, button: 2 })); true`);
          m = await menu();
          assert.ok(m.open && m.left >= 8 && m.top >= 8 && m.right <= 1272 && m.bottom <= 792, `a right click at ${x},${y}: the menu is inside the window ` + JSON.stringify(m));
          await press("Escape", "Escape");
        }
        assert.equal(await ev(`dialogs`), 0, "no dialog opened from 900px");
        // Copy link from the bar, then the address opened: the thread at the post, marked for 2 seconds.
        await ev(`(() => { const b = document.getElementById("posts"); b.scrollTop += document.getElementById("post-12").getBoundingClientRect().top - b.getBoundingClientRect().top - 100; return true; })()`);   // a tall post: its top on screen
        await settle();
        p = await rect("#post-12");
        await mouse("mouseMoved", p.left + 200, p.top + 40);
        const cl = await rect("#post-12 [data-copylink]");
        await click(cl.x, cl.y);
        await until(`copied.length === 3`, "Copy link from the bar");
        const link = await ev(`copied[2]`);
        assert.equal(link, `${base}/index.html?fixtures=1#inbox/topic/10/post/12`);
        await send("Emulation.setDeviceMetricsOverride", { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
        await send("Page.navigate", { url: "about:blank" });
        await until(`location.href === "about:blank"`, "a blank page");
        await send("Page.navigate", { url: link });
        await until(`!!document.querySelector("#post-12.marked")`, "the post marked");
        await settle();
        const at12 = await ev(`(() => { const p = document.getElementById("post-12").getBoundingClientRect(), b = document.getElementById("posts").getBoundingClientRect(); return p.top >= b.top && p.top < b.top + 100 && document.getElementById("posts").scrollTop < document.getElementById("posts").scrollHeight - b.height - 1; })()`);
        assert.ok(at12, "opening the address scrolls the thread to the post, a post taller than the thread at its top, and not to the newest");
        assert.equal(await ev(`document.querySelectorAll("#posts .marked").length`), 1, "only that post is marked");
        await until(`!document.querySelector("#post-12.marked")`, "the mark to go");
        // The copy row names its key by the browser's platform (D-364-3): ⌘C for a Mac, Ctrl+C for any other.
        for (const [platform, key] of [["MacIntel", "⌘C"], ["iPhone", "⌘C"], ["Win32", "Ctrl+C"], ["Linux x86_64", "Ctrl+C"]]) {
          await open("#needs/topic/10", 1280, 800, false, platform);
          await ev(`document.getElementById("post-14").dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 400, clientY: 300, button: 2 })); true`);
          m = await menu();
          assert.deepEqual(m.rows.map(r => r[0] + " " + r[1]), ["Reply R", "Copy text " + key, "Copy link "], `platform ${platform}: the copy row's key ` + JSON.stringify(m));
          await press("Escape", "Escape");
        }
        // A post the thread does not hold, and a thread not found (D-389-1).
        await open("#needs/topic/10/post/9999", 1280);
        await until(`document.getElementById("toast").textContent === "That post is not in this thread."`, "the toast");
        assert.ok(await ev(`document.getElementById("posts").scrollTop === 0 && !document.querySelector("#posts .marked")`), "the thread opens at its top, with no mark");
        await open("#needs/topic/424242", 1280);
        await until(`/Could not load/.test(document.getElementById("thread").textContent)`, "the thread not found");
        const notFound = await ev(`document.getElementById("thread").innerText`);
        await open("#needs/topic/424242/post/3", 1280);
        await until(`/Could not load/.test(document.getElementById("thread").textContent)`, "the post's thread not found");
        assert.equal(await ev(`document.getElementById("thread").innerText`), notFound, "a post's address in a thread not found shows what the thread's own address does");

        // 390px: no bar; a long press opens the sheet with the same rows, as compact rows with their icons.
        await open("#needs/topic/10", 390, 800, true);
        await ev(`document.getElementById("post-12").scrollIntoView({ block: "start" }); true`);
        await settle();
        assert.equal(await ev(`getComputedStyle(document.querySelector("#post-12 .pbar")).display`), "none", "390px: a post has no bar");
        p = await rect("#post-12 .who");
        await send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x: p.left + 4, y: p.y }] });
        await until(`document.getElementById("sheet").open`, "the long press's sheet");
        await send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
        const rows = await ev(`[...document.querySelectorAll("#sheet .list-acts > button")].map(b => { const r = b.getBoundingClientRect(), c = getComputedStyle(b); return { text: b.textContent.trim(), cls: b.className, icon: !!b.querySelector("svg"), h: r.height, bg: c.backgroundColor, radius: c.borderTopLeftRadius }; })`);
        assert.deepEqual(rows.map(r => r.text), ["Reply", "Copy text", "Copy link", "Cancel"], "390px: the sheet's rows " + JSON.stringify(rows));
        for (const r of rows.slice(0, 3)) assert.ok(r.cls === "srow" && r.icon && r.h >= 44 && r.h <= 52 && r.bg === "rgba(0, 0, 0, 0)" && r.radius === "0px", "390px: a compact row with its icon, not a full-width button " + JSON.stringify(r));
        assert.equal((await menu()).open, false, "390px: no menu beside the post");
        // With text of the post selected, the long press's sheet has Quote too: the same rows as the menu.
        await ev(`document.getElementById("sheet").close(); true`);
        await until(`!document.getElementById("sheet").open`, "the sheet closed");
        assert.equal(await ev(`(() => { const w = document.createTreeWalker(document.querySelector("#post-12 .body, #post-12"), NodeFilter.SHOW_TEXT); let n; while ((n = w.nextNode())) if (n.data.trim().length > 8) break; const r = document.createRange(); r.setStart(n, 0); r.setEnd(n, 6); const s = getSelection(); s.removeAllRanges(); s.addRange(r); return postRows("12").map(x => x[1]).join(); })()`), "Quote,Reply,Copy text,Copy link", "390px: selected text in a post adds Quote to its rows");
        ws.close();
      } finally { await page.close(); }
      console.log("ok   headless Chrome: at 1280px hovering or focusing a post shows its bar (Reply, Copy text, Copy link, ⋯) and tint; a right click opens the menu at the pointer, inside the window at each corner; ⋯, the menu key and Shift+F10 open it under ⋯; Quote only with a selection; Escape, a click outside and scrolling close it; the arrows, Enter, Q, R and Ctrl+C work it, and no dialog opens; Copy link's address opens the thread at the post, marked for 2 seconds; a missing post or thread is handled; at 390px a long press opens the same rows as compact rows");
    }
    // One Chrome serves every page of the run (t-685): a Chrome for each page would start the program again.
    assert.equal(started.filter(f => f === chrome).length, 1, "Chrome was started once for the whole run: " + started.join(" "));
  } catch (e) { failed = e; }
  if (stopChrome) await stopChrome();
  near.close(); far.close();
  fs.rmSync(profile, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
  if (failed) { console.error("FAIL headless Chrome:", failed.message); process.exit(1); }
  process.exit(0);
})();
