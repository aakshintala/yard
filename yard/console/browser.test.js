"use strict";
/* Runs the real page in headless Chrome against fixtures, with no dependency. Run by check.sh; skipped, with a
   line saying so, when no Chrome is found (set CHROME to its path). Two things only a browser can show:
   - a post that tries to load things (raw HTML, an image, a script) makes no request, to any origin;
   - at 390px a wide table and a long code line scroll inside the post and the page does not scroll sideways;
   - at 390px a card's detail is closed under "Show the detail", in the fixed-width face, and scrolls inside the post. */
const http = require("node:http");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const assert = require("node:assert/strict");
const { execFile } = require("node:child_process");

const chrome = [process.env.CHROME, "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome", "/usr/bin/google-chrome", "/usr/bin/chromium", "/usr/bin/chromium-browser"]
  .find(p => p && fs.existsSync(p));
if (!chrome) { console.log("browser.test.js: no Chrome found, skipping"); process.exit(0); }

const serve = handler => new Promise(r => { const s = http.createServer(handler); s.listen(0, "127.0.0.1", () => r(s)); });
const wide = "| " + Array.from({ length: 8 }, (_, i) => `column${i}_with_a_long_unbreakable_name`).join(" | ") + " |\n|" + "---|".repeat(8) + "\n| " + Array.from({ length: 8 }, (_, i) => `value${i}_that_does_not_wrap_at_all_here`).join(" | ") + " |";
const longCode = "```\n" + "yard decision record --owner-said D-118-2 --text ".repeat(6) + "\n```";

const harness = `<!doctype html><meta charset="utf-8"><body><iframe id="f" style="width:390px;height:900px;border:0" src="index.html?fixtures=1#needs/topic/10"></iframe>
<pre id="result"></pre><script>
const f = document.getElementById("f");
let tries = 0;
const look = () => {
  const d = f.contentDocument, thread = d && d.getElementById("thread");
  const post = d && d.getElementById("post-99"), card = d && d.getElementById("post-98");
  if ((!post || !card) && ++tries < 100) return setTimeout(look, 50);
  const det = card.querySelector("details"), pre = det && det.querySelector("pre.detail");
  const closed = { open: det && det.open, summary: det && det.querySelector("summary").innerText.trim(), shown: pre && pre.checkVisibility(),
    body: card.querySelector(".body") && card.querySelector(".body").getBoundingClientRect().height };
  if (det) det.open = true;
  const de = d.documentElement;
  const over = sel => [...d.querySelectorAll(sel)].map(e => ({ scroll: e.scrollWidth, client: e.clientWidth, right: e.getBoundingClientRect().right, overflowX: getComputedStyle(e).overflowX }));
  document.getElementById("result").textContent = JSON.stringify({
    found: !!post, page: { scroll: de.scrollWidth, client: de.clientWidth }, body: d.body.scrollWidth, thread: { scroll: thread.scrollWidth, client: thread.clientWidth },
    tables: over("#post-99 .md table"), pres: over("#post-99 .md pre"),
    card: { closed, font: pre && getComputedStyle(pre).fontFamily, md: !!(det && det.querySelector(".md")), opened: over("#post-98 pre.detail") },
    loaders: d.querySelectorAll("#thread .md img, #thread .md iframe, #thread .md script, #thread .md link, #thread .md object, #thread .md embed, #thread .md svg, #thread .md source, #thread .md video, #thread .md audio").length
  });
};
f.addEventListener("load", look);
</script>`;

/* The activity indicator as Chrome computes it: one thread with a role working, one where roles only hold the post. */
const activityHarness = `<!doctype html><meta charset="utf-8"><body>
<iframe id="a" style="width:390px;height:900px" src="index.html?fixtures=1#w/fiber-cutover/topic/30"></iframe>
<iframe id="b" style="width:390px;height:900px" src="index.html?fixtures=1#w/identities/topic/85"></iframe>
<pre id="result"></pre><script>
let tries = 0;
const read = f => {
  const d = f.contentDocument, ind = d && d.querySelector("#activity .ind");
  if (!ind) return null;
  const s = getComputedStyle(ind);
  return { moving: ind.parentElement.classList.contains("moving"), animation: s.animationName, fill: s.backgroundColor, border: s.borderTopColor, borderWidth: s.borderTopWidth };
};
const look = () => {
  const a = read(document.getElementById("a")), b = read(document.getElementById("b"));
  if ((!a || !b) && ++tries < 100) return setTimeout(look, 50);
  document.getElementById("result").textContent = JSON.stringify({ working: a, holding: b });
};
setTimeout(look, 100);
</script>`;

(async () => {
  const far = await serve((req, res) => { farLog.push(req.url); res.writeHead(404).end(); });
  const farLog = [];
  const farUrl = `http://127.0.0.1:${far.address().port}`;
  const nearLog = [];
  const near = await serve((req, res) => {
    const url = new URL(req.url, "http://x");
    nearLog.push(url.pathname);
    if (url.pathname === "/harness.html") return res.writeHead(200, { "content-type": "text/html" }).end(harness);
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
      d.posts.push({ ...d.posts.find(p => p.id === 14), id: 99, text: `A wide table and a long code line.\n\n${wide}\n\n${longCode}`, headline: "A wide table and a long code line." });
      d.posts.push({ ...d.posts.find(p => p.id === 14), id: 98, sender: "yardd", kind: "alert", card: true, headline: "Fix it (t-5) is stopped: CI failed",
        text: "Fix it (t-5) is stopped: CI failed\n\nIt waits on you.", detail: "seen: " + "a_long_unbroken_log_line_".repeat(12) + "\n**not bold**" });
      body = JSON.stringify(d);
    }
    res.writeHead(200, { "content-type": type }).end(body);
  });
  const base = `http://127.0.0.1:${near.address().port}`;
  const profile = fs.mkdtempSync(path.join(os.tmpdir(), "yard-chrome-"));
  const dump = (url, ...flags) => new Promise((resolve, reject) => execFile(chrome, ["--headless=new", "--disable-gpu", "--no-sandbox", "--no-first-run", `--user-data-dir=${profile}`, "--virtual-time-budget=8000", ...flags, "--dump-dom", url],
    { timeout: 60000, maxBuffer: 1 << 24 }, (e, out) => e ? reject(e) : resolve(out)));
  let failed = null;
  try {
    // Control: a raw <img> to the far origin is seen by the far server, so an empty log below means something.
    nearLog.length = 0;
    const ctl = await serve((req, res) => res.writeHead(200, { "content-type": "text/html" }).end(`<!doctype html><img src="${farUrl}/control.png">`));
    await dump(`http://127.0.0.1:${ctl.address().port}/`);
    ctl.close();
    assert.ok(farLog.includes("/control.png"), "the control image reached the far server: the harness can see a request");
    farLog.length = 0; nearLog.length = 0;

    const out = await dump(`${base}/harness.html`);
    const m = /<pre id="result">([\s\S]*?)<\/pre>/.exec(out);
    assert.ok(m, "the harness wrote a result: " + out.slice(0, 300));
    const r = JSON.parse(m[1].replace(/&quot;/g, '"').replace(/&amp;/g, "&").replace(/&lt;/g, "<").replace(/&gt;/g, ">"));
    assert.ok(r.found, "the wide post is on the page");

    // No request leaves the origin, and the origin is asked only for the page's own files.
    assert.deepEqual(farLog, [], "no request reached another origin");
    const own = nearLog.filter(p => p !== "/favicon.ico");
    assert.ok(own.every(p => /^\/(harness\.html|index\.html|app\.css|app\.js|origin\.js|marks\.json|auth\/origin|fonts\/[\w-]+\.woff2|vendor\/markdown-it\.min\.js|fixtures\/.*\.json)$/.test(p)), "the origin was asked for " + own.join(" "));
    assert.equal(r.loaders, 0, "a post draws no img, iframe, script, link, svg, object, embed, source, video or audio");

    // 390px: the table and the code scroll inside the post; the page does not scroll sideways.
    assert.ok(r.tables.length === 1 && r.tables[0].scroll > r.tables[0].client, "the wide table scrolls inside the post: " + JSON.stringify(r.tables));
    assert.ok(r.pres.length === 1 && r.pres[0].scroll > r.pres[0].client, "the long code line scrolls inside the post: " + JSON.stringify(r.pres));
    for (const e of r.tables.concat(r.pres)) assert.ok(/^(auto|scroll)$/.test(e.overflowX), "it scrolls on its own, not through its container: " + JSON.stringify(e));
    for (const e of r.tables.concat(r.pres)) assert.ok(e.right <= 390, "a post's table or code ends inside the 390px page: " + JSON.stringify(e));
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
    // The activity indicator: a filled, pulsing dot while a role works and a still ring while roles only hold the post;
    // with reduced motion the working dot is filled and does not pulse, the holding one is still a ring.
    const indicators = async flags => {
      const o = await dump(`${base}/activity.html`, ...flags);
      const m = /<pre id="result">([\s\S]*?)<\/pre>/.exec(o);
      assert.ok(m, "the activity harness wrote a result");
      const v = JSON.parse(m[1].replace(/&quot;/g, '"').replace(/&amp;/g, "&"));
      assert.ok(v.working && v.holding, "both indicators are on the page: " + m[1]);
      return v;
    };
    const clear = "rgba(0, 0, 0, 0)";
    for (const [name, flags, pulses] of [["with motion", [], true], ["with reduced motion", ["--force-prefers-reduced-motion"], false]]) {
      const { working, holding } = await indicators(flags);
      assert.ok(working.moving && !holding.moving, name + ": only the working thread moves");
      assert.notEqual(working.fill, clear, name + ": the working indicator is a filled dot: " + JSON.stringify(working));
      assert.equal(holding.fill, clear, name + ": the holding indicator is a ring, not filled: " + JSON.stringify(holding));
      assert.notEqual(holding.border, clear, name + ": the ring has an outline");
      assert.equal(holding.animation, "none", name + ": the ring is still");
      if (pulses) assert.equal(working.animation, "act-pulse", name + ": the working dot pulses");
      else assert.equal(working.animation, "none", name + ": the working dot does not pulse");
    }
    console.log("ok   headless Chrome: the activity indicator pulses while a role works, is a filled dot under reduced motion, and a ring while roles hold the post");
    console.log("ok   headless Chrome: no request leaves the origin; the wide table and code scroll inside the post at 390px");
    console.log("ok   headless Chrome: at 390px a card's detail is closed under Show the detail, fixed-width, and scrolls inside the post");
  } catch (e) { failed = e; }
  near.close(); far.close();
  fs.rmSync(profile, { recursive: true, force: true });
  if (failed) { console.error("FAIL headless Chrome:", failed.message); process.exit(1); }
  process.exit(0);
})();
