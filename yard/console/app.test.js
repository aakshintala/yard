"use strict";
/* Runs app.js against a stub page, with no browser and no dependency. Run by check.sh. */
const vm = require("node:vm");
const fs = require("node:fs");
const path = require("node:path");
const assert = require("node:assert/strict");

const src = fs.readFileSync(path.join(__dirname, "app.js"), "utf8");

/* A page whose elements are made on first use, one per selector. */
function boot({ fixtures, fetch, hash = "", wide = false }) {
  const els = {}, listeners = {}, winListeners = {}, store = new Map();
  let isWide = wide;
  const el = sel => els[sel] || (els[sel] = {
    sel, innerHTML: "", textContent: "", value: "", hidden: false, open: false, disabled: false, dataset: {}, style: {},
    classList: { toggle() {} }, setAttribute() {}, focus() {}, showModal() {}, close() {}, click() { this.clicked = (this.clicked || 0) + 1; }
  });
  const document = {
    title: "", hidden: false, activeElement: null, body: { style: {} },
    querySelector: el, querySelectorAll: () => [], contains: () => true,
    addEventListener: (n, f) => { listeners[n] = f; }
  };
  const ctx = vm.createContext({
    document, URLSearchParams, JSON, Promise, Date, setTimeout, clearTimeout, console,
    location: { search: fixtures ? "?fixtures=1" : "", hash },
    window: { addEventListener: (n, f) => { winListeners[n] = f; }, scrollTo() {}, matchMedia: () => ({ matches: isWide }) },
    setInterval() {}, fetch,
    localStorage: { getItem: k => store.get(k) ?? null, setItem: (k, v) => store.set(k, v), removeItem: k => store.delete(k) }
  });
  vm.runInContext(src, ctx);
  const run = code => vm.runInContext(code, ctx);
  const click = async button => listeners.click({ target: { closest: () => button }, preventDefault() {} });
  const key = (k, mods = {}) => { const e = { key: k, prevented: false, preventDefault() { this.prevented = true; }, ...mods }; listeners.keydown(e); return e; };
  const go = h => { ctx.location.hash = h; winListeners.hashchange(); };
  const resize = w => { isWide = w; winListeners.resize(); };
  return { el, run, click, key, go, ctx, resize, input: target => listeners.input({ target }), document, store };
}
const tick = () => new Promise(r => setTimeout(r, 0));
const down = async () => ({ ok: false, status: 404, text: async () => "", json: async () => ({}) });
const closedTopics = (n, extra = {}) => Array.from({ length: n }, (_, i) => ({
  id: 1000 + i, kind: "note", at: 1, last_at: 1, from: "owner", to: "surveyor", ticket: null, label: "note", keep_list: false,
  title: `topic ${i}`, state: "closed", owes: null, replies: 0, last: "", closed_at: 5000, closed_by: "owner",
  closed_post: 9000 - ((i * 7) % 45), ...extra   // one closed_at for all, closing-post ids out of topic-id order
}));
const cases = [];
const test = (name, fn) => cases.push([name, fn]);

test("fixture paging follows closing-post ids, even with one closed_at", async () => {
  const page = boot({ fixtures: true, fetch: down });
  const all = JSON.stringify({ topics: closedTopics(45) });
  const seen = [];
  let before = "";
  for (let i = 0; i < 5; i++) {
    const r = JSON.parse(page.run(`fixtureTopics(${JSON.stringify("topics?state=closed" + before)}, ${JSON.stringify(all)})`));
    seen.push(...r.topics.map(t => t.closed_post));
    if (r.next_before == null) break;
    before = `&before=${r.next_before}`;
  }
  assert.equal(seen.length, 45);
  assert.equal(new Set(seen).size, 45);
  assert.deepEqual(seen, [...seen].sort((a, b) => b - a));
});

test("Show older reports an HTTP error and a malformed body, and does not throw", async () => {
  for (const reply of [{ ok: false, status: 500, text: async () => "{}" }, { ok: true, status: 200, text: async () => "not json" }]) {
    const page = boot({ fixtures: true, fetch: async url => /topics\.json/.test(url) ? reply : down() });
    await tick();
    page.run(`state.detail = { kind: "archive", id: "closed" }`);
    await page.click({ dataset: { older: "9000" } });
    assert.match(page.el("#toast").textContent, /Could not load older topics/);
  }
});

test("a ticket page with more than one page of closed topics can show the rest", async () => {
  const closed = closedTopics(25, { ticket: "t-49" });
  const page = boot({ fixtures: true, fetch: async url => /topics\.json/.test(url) ? { ok: true, status: 200, text: async () => JSON.stringify({ topics: closed }) } : down() });
  await tick();
  page.run(`state.detail = { kind: "t", id: "t-49" }`);
  const t = { id: "t-49", repo: "fiber", title: "x", position: "p", group: "ready", done_when: [], steps: [], decisions: [] };
  const first = JSON.parse(page.run(`fixtureTopics("topics?state=closed&ticket=t-49", ${JSON.stringify(JSON.stringify({ topics: closed }))})`));
  assert.equal(first.topics.length, 20);
  const html = page.run(`ticketView(${JSON.stringify(t)}, [{ topics: [] }, ${JSON.stringify(first)}])`);
  assert.match(html, /data-older="[0-9]+"/);
  await page.click({ dataset: { older: String(first.next_before) } });
  assert.equal(page.run("older.length"), 5);
  assert.doesNotMatch(page.run(`ticketView(${JSON.stringify(t)}, [{ topics: [] }, ${JSON.stringify(first)}])`), /data-older/);
});

test("a topic that closes while the reply box has focus is redrawn as closed", async () => {
  const page = boot({ fixtures: true, fetch: down });
  await tick();
  const topic = state => ({ id: 1, kind: "note", at: 1, last_at: 1, from: "owner", to: "surveyor", ticket: null, label: "note", keep_list: false,
    title: "t", state, owes: state === "open" ? "surveyor" : null, closed_at: 2, closed_by: "surveyor", question: null,
    posts: [{ id: 1, at: 1, sender: "owner", kind: "note", text: "hi" }] });
  page.run(`state.detail = { kind: "topic", id: 1 }; data["topics/1"] = ${JSON.stringify(topic("closed"))}`);
  page.el("#detail .topic").dataset.state = "open";   // what is on screen
  const box = page.el("#reply-text");
  page.document.activeElement = box;
  page.document.querySelectorAll = () => [box];
  page.run("renderDetail(false)");
  assert.match(page.el("#detail .screen").innerHTML, /Nothing more can be written/);
});

test("a reply edited while it is sent keeps the new text and its draft", async () => {
  let release;
  const post = new Promise(r => { release = r; });
  const page = boot({ fixtures: false, fetch: async (url, opt) => opt && opt.method === "POST" ? post : down() });
  await tick();
  const box = page.el("#reply-text");
  Object.assign(box, { value: "first", dataset: { draft: "1" } });
  page.input(box);
  const sending = page.click({ dataset: { reply: "1" }, disabled: false });
  await tick();
  box.value = "first, and more";
  page.input(box);
  release({ ok: true, status: 200, json: async () => ({ ok: true }) });
  await sending;
  assert.equal(box.value, "first, and more");
  assert.equal(page.store.get("yard.draft.1"), "first, and more");
});

test("a reply left as sent clears the box and its draft", async () => {
  const page = boot({ fixtures: false, fetch: async (url, opt) => opt && opt.method === "POST" ? { ok: true, status: 200, json: async () => ({ ok: true }) } : down() });
  await tick();
  const box = page.el("#reply-text");
  Object.assign(box, { value: "first", dataset: { draft: "1" } });
  page.input(box);
  await page.click({ dataset: { reply: "1" }, disabled: false });
  assert.equal(box.value, "");
  assert.equal(page.store.has("yard.draft.1"), false);
});

test("the page title counts the topics that owe the owner", async () => {
  const page = boot({ fixtures: true, fetch: down });
  await tick();
  page.run(`data["needs-you"] = { topics: [{}, {}, {}], alerts: [] }; render()`);
  assert.equal(page.document.title, "(3) Yard");
  page.run(`data["needs-you"] = { topics: [], alerts: [] }; render()`);
  assert.equal(page.document.title, "Yard");
});

test("the hash names the tab and the open item, and a bad hash falls back to Needs you", async () => {
  const page = boot({ fixtures: true, fetch: down });
  const parse = h => JSON.parse(page.run(`JSON.stringify(parseRoute(${JSON.stringify(h)}))`));
  assert.deepEqual(parse("#tickets/t/t-49"), { tab: "tickets", detail: { kind: "t", id: "t-49" } });
  assert.deepEqual(parse("#needs/topic/12"), { tab: "needs", detail: { kind: "topic", id: "12" } });
  assert.deepEqual(parse("#roles"), { tab: "roles", detail: null });
  assert.deepEqual(parse(""), { tab: "needs", detail: null });
  assert.deepEqual(parse("#nope/x/1"), { tab: "needs", detail: null });
  assert.deepEqual(parse("#roles/r/%E0"), { tab: "roles", detail: null });
  assert.equal(page.run(`routeOf("roles", { kind: "r", id: "a b/c" })`), "roles/r/a%20b%2Fc");
  assert.deepEqual(parse("#" + page.run(`routeOf("roles", { kind: "r", id: "a b/c" })`)), { tab: "roles", detail: { kind: "r", id: "a b/c" } });
});

test("a pasted link opens its view, a row click sets the hash, and Back closes it", async () => {
  const page = boot({ fixtures: true, fetch: down, hash: "#tickets/t/t-49" });
  await tick();
  assert.equal(page.run("state.tab"), "tickets");
  assert.equal(page.run("state.detail.id"), "t-49");
  await page.click({ dataset: { open: "topic", id: "3" } });
  assert.equal(page.ctx.location.hash, "tickets/topic/3");
  page.go("tickets/topic/3");
  assert.equal(page.run("state.detail.kind"), "topic");
  page.go("tickets/t/t-49");   // Back
  assert.equal(page.run("state.detail.kind"), "t");
  page.go("tickets");
  assert.equal(page.run("state.detail"), null);
  assert.equal(page.el("#detail").hidden, true);
});

test("the open item's row is marked, and only that row", async () => {
  const page = boot({ fixtures: true, fetch: down, wide: true });
  await tick();
  const row = (open, id) => ({ dataset: { open, id }, attrs: {}, setAttribute(k, v) { this.attrs[k] = v; }, focus() {} });
  const rows = [row("topic", "1"), row("topic", "2"), row("t", "2")];
  page.document.querySelectorAll = sel => sel === "#main .row[data-open]" ? rows : [];
  page.go("needs/topic/2");
  assert.deepEqual(rows.map(r => r.attrs["aria-current"]), ["false", "true", "false"]);
  page.go("needs");
  assert.deepEqual(rows.map(r => r.attrs["aria-current"]), ["false", "false", "false"]);
});

/* Serves the checked-in fixtures, so a screen has its real data. */
const fromFixtures = async url => {
  try {
    const text = fs.readFileSync(path.join(__dirname, url), "utf8");
    return { ok: true, status: 200, text: async () => text, json: async () => JSON.parse(text) };
  } catch { return down(); }
};

test("a ticket opened by link shows the segment that holds its row", async () => {
  const pasted = boot({ fixtures: true, fetch: fromFixtures, hash: "#tickets/t/t-49" });   // t-49 is parked
  for (let i = 0; i < 5; i++) await tick();
  assert.equal(pasted.run("state.tseg"), "parked");
  assert.match(pasted.el("#main").innerHTML, /data-id="t-49"/);
  const page = boot({ fixtures: true, fetch: fromFixtures, hash: "#tickets" });
  for (let i = 0; i < 5; i++) await tick();
  assert.equal(page.run("state.tseg"), "flight");
  page.go("tickets/t/t-55");   // ready
  assert.equal(page.run("state.tseg"), "ready");
  assert.match(page.el("#main").innerHTML, /data-id="t-55"/);
});

test("a topic listed twice marks the row that was opened", async () => {
  const page = boot({ fixtures: true, fetch: down, wide: true });
  await tick();
  const row = (id, src) => ({ dataset: { open: "topic", id, ...(src && { src }) }, attrs: {}, setAttribute(k, v) { this.attrs[k] = v; }, focus() {} });
  const waiting = row("2"), alert = row("2", "alert");
  page.document.querySelectorAll = sel => sel === "#main .row[data-open]" ? [waiting, alert] : [];
  const marks = () => [waiting, alert].map(r => r.attrs["aria-current"]);
  await page.click(alert); page.go("needs/topic/2");
  assert.deepEqual(marks(), ["false", "true"]);
  await page.click(waiting);   // the same item, from the other row
  assert.deepEqual(marks(), ["true", "false"]);
  page.go("needs"); page.go("needs/topic/2");   // a pasted link: the first row
  assert.deepEqual(marks(), ["true", "false"]);
});

test("the page scroll lock follows the viewport width while a detail is open", async () => {
  const page = boot({ fixtures: true, fetch: down, wide: true });
  await tick();
  const body = page.document.body.style;
  page.go("needs/topic/2");
  assert.equal(body.overflow, "");
  page.resize(false);
  assert.equal(body.overflow, "hidden");
  page.resize(true);
  assert.equal(body.overflow, "");
  page.resize(false); page.go("needs");   // closing the detail unlocks
  assert.equal(body.overflow, "");
});

test("j and k step through the rows and stop at the ends", async () => {
  const page = boot({ fixtures: true, fetch: down });
  const step = (n, i, d) => page.run(`step(${n}, ${i}, ${d})`);
  assert.equal(step(3, -1, 1), 0);
  assert.equal(step(3, -1, -1), 2);
  assert.equal(step(3, 0, -1), 0);
  assert.equal(step(3, 2, 1), 2);
  assert.equal(step(3, 1, 1), 2);
  assert.equal(step(0, -1, 1), -1);
});

test("keys do nothing while typing, except Esc and the send chord", async () => {
  const page = boot({ fixtures: true, fetch: down });
  const act = (key, ctx, mods = {}) => page.run(`keyAction(${JSON.stringify({ key, ...mods })}, ${JSON.stringify({ typing: false, sheet: false, g: false, ...ctx })})`);
  assert.equal(act("j", {}), "next");
  assert.equal(act("ArrowUp", {}), "prev");
  assert.equal(act("j", { typing: true }), null);
  assert.equal(act("r", { typing: true }), null);
  assert.equal(act("?", { typing: true }), null);
  assert.equal(act("Escape", { typing: true }), "clear");
  assert.equal(act("Escape", { sheet: true }), null);
  assert.equal(act("Enter", { typing: true }, { metaKey: true }), "send");
  assert.equal(act("Enter", { typing: true }, { ctrlKey: true }), "send");
  assert.equal(act("Enter", { typing: true }), null);
  assert.equal(act("j", { sheet: true }), null);
  assert.equal(act("j", {}, { metaKey: true }), null);
  assert.equal(act("t", { g: true }), "tab:tickets");
  assert.equal(act("a", { g: true }), "tab:activity");
  assert.equal(act("t", {}), null);
  assert.equal(act("?", {}), "help");
});

test("g then t switches tab, Esc clears the selection, Cmd-Enter in the reply box sends", async () => {
  const page = boot({ fixtures: true, fetch: down, hash: "#needs/topic/1" });
  await tick();
  page.key("g"); page.key("t");
  assert.equal(page.ctx.location.hash, "tickets");
  page.go("tickets");
  assert.equal(page.run("state.tab"), "tickets");
  page.go("tickets/topic/1");
  const box = page.el("#reply-text");
  Object.assign(box, { tagName: "TEXTAREA", id: "reply-text" });
  page.document.activeElement = box;
  page.key("j");
  const send = page.el("#detail [data-reply]");
  const e = page.key("Enter", { metaKey: true });
  assert.equal(send.clicked, 1);
  assert.equal(e.prevented, true);
  page.key("Escape");
  assert.equal(page.ctx.location.hash, "tickets");
});

test("a draft reply survives switching to another topic and back", async () => {
  const page = boot({ fixtures: true, fetch: down });
  await tick();
  const topic = id => ({ id, kind: "note", at: 1, last_at: 1, from: "owner", to: "surveyor", ticket: null, label: "note", keep_list: false,
    title: "t", state: "open", owes: "owner", closed_at: null, closed_by: null, question: null, posts: [] });
  page.go("needs/topic/1");
  page.input({ dataset: { draft: "1" }, value: "half a thought" });
  page.go("needs/topic/2");
  assert.doesNotMatch(page.run(`topicView(${JSON.stringify(topic(2))})`), /half a thought/);
  page.go("needs/topic/1");
  assert.match(page.run(`topicView(${JSON.stringify(topic(1))})`), /half a thought/);
});

test("toast keeps #toast rendered: cleared before the message, never hidden, cleared when it expires", async () => {
  const page = boot({ fixtures: true, fetch: down });
  await tick();
  const t = page.el("#toast"), log = [];
  let text = "";
  Object.defineProperty(t, "hidden", { get: () => false, set: v => log.push(`hidden=${v}`) });
  Object.defineProperty(t, "textContent", { get: () => text, set: v => { text = v; log.push(`text=${v}`); } });
  let expire;
  page.ctx.setTimeout = f => { expire = f; return 1; };
  page.run(`toast("x")`);
  assert.deepEqual(log, ["text=", "text=x"]);
  expire();
  assert.deepEqual(log, ["text=", "text=x", "text="]);
});

test("the footer is not a live region; a change into or out of the error state is toasted", async () => {
  const html = fs.readFileSync(path.join(__dirname, "index.html"), "utf8");
  const foot = html.match(/<div[^>]*id="foot"[^>]*>/)[0];
  assert.doesNotMatch(foot, /role=|aria-live/);
  assert.doesNotMatch(html.match(/<div[^>]*id="toast"[^>]*>/)[0], /\bhidden\b/);
  const page = boot({ fixtures: true, fetch: down });
  await tick();
  page.run(`for (const k in errors) delete errors[k]; renderFoot()`);   // every fetch above failed: start from no error
  page.el("#toast").textContent = "";
  page.run(`renderFoot()`);
  assert.equal(page.el("#toast").textContent, "", "no change: no toast");
  page.run(`errors.system = "HTTP 500"; renderFoot()`);
  assert.match(page.el("#toast").textContent, /Could not reach yardd/);
  page.el("#toast").textContent = "";
  page.run(`renderFoot()`);
  assert.equal(page.el("#toast").textContent, "", "still failing: no second toast");
  page.run(`delete errors.system; renderFoot()`);
  assert.match(page.el("#toast").textContent, /yardd is back/);
});

test("a rewrite that adds a row above the reading position keeps the row being read where it was", async () => {
  const page = boot({ fixtures: true, fetch: down });
  await tick();
  const box = { scrollTop: 500 };
  page.document.scrollingElement = box;
  page.el("header.top").getBoundingClientRect = () => ({ bottom: 56 });
  // Rows are 50px tall; row n sits at 50 * n - scrollTop + 56 (the list starts under the header).
  const rows = (ids, offset) => ids.map((id, i) => ({
    dataset: { id }, textContent: `item ${id}`, setAttribute() {},
    getBoundingClientRect: () => { const top = 56 + 50 * i + offset - box.scrollTop; return { top, bottom: top + 50 }; }
  }));
  let list = rows(["a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l"], 0);
  page.document.querySelectorAll = () => list;
  const before = list[10].getBoundingClientRect().top;   // row "k" is the first row on screen
  page.run(`data["needs-you"] = { topics: [], alerts: [] }`);
  const main = page.el("#main");
  Object.defineProperty(main, "innerHTML", { get: () => "", set: () => { list = rows(["new", "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l"], 0); } });
  page.run("render()");
  assert.equal(box.scrollTop, 550);
  assert.equal(list[11].getBoundingClientRect().top, before, "row k did not move on screen");
  // The poll also changed the text of row "k" (a reply arrived): it is found again by its item.
  box.scrollTop = 500; list = rows(["a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l"], 0);
  const at = list[10].getBoundingClientRect().top;
  Object.defineProperty(main, "innerHTML", { get: () => "", set: () => {
    list = rows(["new", "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l"], 0);
    list[11].textContent = "item k, one more reply";
  } });
  page.run("render()");
  assert.equal(box.scrollTop, 550);
  assert.equal(list[11].getBoundingClientRect().top, at, "row k did not move on screen");
  // Two rows name one item and both changed text: the second of them is still the second.
  const twin = ids => rows(ids, 0).map(r => (r.dataset.open = "r", r));
  const ids = ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "k", "l"];
  box.scrollTop = 550; list = twin(ids);   // the second "k" is the first row on screen
  list.forEach(r => { r.textContent += " (old)"; });
  const twinAt = list[11].getBoundingClientRect().top;
  Object.defineProperty(main, "innerHTML", { get: () => "", set: () => { list = twin(["new", ...ids]); } });
  page.run("render()");
  assert.equal(box.scrollTop, 600);
  assert.equal(list[12].getBoundingClientRect().top, twinAt, "the second row k did not move on screen");
  // A new row for the same item arrived as well: which one was being read is unknown, so nothing is held.
  box.scrollTop = 550; list = twin(ids);
  list.forEach(r => { r.textContent += " (old)"; });
  Object.defineProperty(main, "innerHTML", { get: () => "", set: () => { list = twin(["k", ...ids]); } });
  page.run("render()");
  assert.equal(box.scrollTop, 550);
  // At the top of the page nothing is held: the new row is in view.
  box.scrollTop = 0; list = rows(["a", "b"], 0);
  page.run("render()");
  assert.equal(box.scrollTop, 0);
});

(async () => {
  let failed = 0;
  for (const [name, fn] of cases) {
    try { await fn(); } catch (e) { failed++; console.error(`app.test.js: FAIL ${name}\n  ${e.message}`); }
  }
  if (failed) process.exit(1);
  console.log(`app.test.js: ${cases.length} cases pass`);
})();
