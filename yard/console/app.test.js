"use strict";
/* Runs app.js against a stub page, with no browser and no dependency. Run by check.sh. */
const vm = require("node:vm");
const fs = require("node:fs");
const path = require("node:path");
const assert = require("node:assert/strict");

const src = fs.readFileSync(path.join(__dirname, "app.js"), "utf8");

/* A page whose elements are made on first use, one per selector. */
function boot({ fixtures, fetch, get, hash = "", wide = false }) {
  const els = {}, listeners = {}, winListeners = {}, store = new Map(), timeouts = [];   // timeouts: each AbortSignal.timeout asked for, to fire by hand
  let isWide = wide;
  const el = sel => els[sel] || (els[sel] = {
    sel, innerHTML: "", textContent: "", value: "", hidden: false, open: false, disabled: false, dataset: {}, style: {},
    classList: { toggle() {} }, setAttribute() {}, focus() { this.focused = (this.focused || 0) + 1; }, showModal() {}, close() {}, click() { this.clicked = (this.clicked || 0) + 1; },
    contains: () => true, querySelector: el
  });
  const document = {
    title: "", hidden: false, activeElement: null, body: { style: {} },
    querySelector: el, querySelectorAll: () => [], contains: () => true,
    addEventListener: (n, f) => { listeners[n] = f; }
  };
  const ctx = vm.createContext({
    document, URLSearchParams, JSON, Promise, Date, setTimeout, clearTimeout, console,
    location: { search: fixtures ? "?fixtures=1" : "", hash, href: "https://yard.example/" },
    window: { addEventListener: (n, f) => { winListeners[n] = f; }, scrollTo() {}, matchMedia: () => ({ matches: isWide }) },
    setInterval() {}, fetch, URL, btoa, AbortSignal: { timeout: ms => { const c = new AbortController(); timeouts.push({ ms, abort: () => c.abort(new Error("timed out")) }); return c.signal; } },
    /* A browser with a passkey: `get` stands in for the device's prompt. */
    PublicKeyCredential: { parseRequestOptionsFromJSON: o => o },
    navigator: { credentials: { get: get || (async () => ({ toJSON: () => ({ id: "cred" }) })) } },
    localStorage: { getItem: k => store.get(k) ?? null, setItem: (k, v) => store.set(k, v), removeItem: k => store.delete(k) }
  });
  vm.runInContext(src, ctx);
  const run = code => vm.runInContext(code, ctx);
  const click = async button => listeners.click({ target: { closest: () => button }, preventDefault() {} });
  const key = (k, mods = {}) => { const e = { key: k, prevented: false, preventDefault() { this.prevented = true; }, ...mods }; listeners.keydown(e); return e; };
  const go = h => { ctx.location.hash = h; winListeners.hashchange(); };
  const resize = w => { isWide = w; winListeners.resize(); };
  return { el, run, click, key, go, ctx, resize, timeouts, input: target => listeners.input({ target }), document, store };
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

test("reply, close, answer and note post to yardd on the session; a keep-list answer is signed", async () => {
  const sent = [], asked = [];
  const page = boot({ fixtures: false, get: async () => ({ toJSON: () => ({ id: "cred" }) }), fetch: async (url, opt) => {
    if (!opt || opt.method !== "POST") return down();
    if (/auth\/challenge$/.test(String(url))) {
      asked.push(JSON.parse(opt.body).path);
      return { ok: true, status: 200, json: async () => ({ assertion: true, publicKey: { challenge: "c" } }) };
    }
    const signed = opt.headers["X-Yard-Assertion"];
    if (signed) assert.deepEqual(JSON.parse(atob(signed)), { id: "cred" });
    sent.push([String(url).replace("https://yard.example/", ""), opt.headers["Content-Type"], JSON.parse(opt.body), !!signed]);
    return { ok: true, status: 200, json: async () => ({ ok: true, text: "done", post: 9, topic: 9 }) };
  } });
  await tick();
  page.run(`data["topics/1"] = { id: 1, state: "open", from: "surveyor", title: "t", ticket: null, keep_list: false,
    question: { options: [{ key: "A", label: "Yes" }] } }`);
  page.run(`data["topics/2"] = { id: 2, state: "open", from: "switchyard", title: "t", ticket: null, keep_list: true,
    question: { options: [{ key: "B", label: "No" }] } }`);
  const box = page.el("#reply-text");
  Object.assign(box, { value: "hi", dataset: { draft: "1" } });
  await page.click({ dataset: { reply: "1" }, disabled: false });
  box.value = "last word";
  await page.click({ dataset: { close: "1" }, disabled: false });
  assert.doesNotMatch(page.el("#sheet-body").innerHTML, /Keep list/);
  await page.click({ dataset: { sheet: "ok" }, disabled: false });
  await page.click({ dataset: { answer: "1", key: "A" }, disabled: false });
  assert.doesNotMatch(page.el("#sheet-body").innerHTML, /Keep list/);
  await page.click({ dataset: { sheet: "ok" }, disabled: false });
  await page.click({ dataset: { answer: "2", key: "B" }, disabled: false });
  assert.match(page.el("#sheet-body").innerHTML, /Keep list/);
  await page.click({ dataset: { sheet: "ok" }, disabled: false });
  await page.click({ dataset: { note: "flywheel" }, disabled: false });
  page.el("#note-text").value = "look";
  await page.click({ dataset: { sheet: "ok" }, disabled: false });
  assert.deepEqual(sent, [
    ["api/topics/1/reply", "application/json", { text: "hi" }, false],
    ["api/topics/1/close", "application/json", { text: "last word" }, false],
    ["api/questions/1/answer", "application/json", { option: "A" }, false],
    ["api/questions/2/answer", "application/json", { option: "B" }, true],
    ["api/roles/flywheel/notes", "application/json", { text: "look" }, false],
  ]);
  assert.deepEqual(asked, ["/api/questions/2/answer"]);
});

test("a write refused with sign_in signs in with the passkey and is sent once more", async () => {
  const calls = [];
  let session = false;
  const reply = (status, j) => ({ ok: status === 200, status, json: async () => j });
  const page = boot({ fixtures: false, get: async o => ({ toJSON: () => ({ id: "cred", for: o.publicKey.challenge }) }), fetch: async (url, opt) => {
    if (!opt || opt.method !== "POST") return down();
    const path = String(url).replace("https://yard.example/", "");
    calls.push(path);
    if (path === "auth/login/options") return reply(200, { publicKey: { challenge: "login" } });
    if (path === "auth/login") { assert.deepEqual(JSON.parse(opt.body), { credential: { id: "cred", for: "login" } }); session = true; return reply(200, { ok: true }); }
    if (path === "auth/challenge") return session ? reply(200, { assertion: true, publicKey: { challenge: "w" } }) : reply(401, { ok: false, error: "sign_in", detail: "sign in" });
    return session ? reply(200, { ok: true, text: "done" }) : reply(401, { ok: false, error: "sign_in", detail: "sign in" });
  } });
  await tick();
  assert.equal((await page.run(`send("topics/1/reply", { text: "hi" }, "done")`)).ok, true);
  assert.deepEqual(calls, ["api/topics/1/reply", "auth/login/options", "auth/login", "api/topics/1/reply"]);
  session = false; calls.length = 0;
  assert.equal((await page.run(`send("actions/pause", {}, "done", true)`)).ok, true);
  assert.deepEqual(calls, ["auth/challenge", "auth/login/options", "auth/login", "auth/challenge", "api/actions/pause"]);
  // A session that will not take: shown, not looped.
  const stuck = boot({ fixtures: false, fetch: async (url, opt) => {
    if (!opt || opt.method !== "POST") return down();
    return /auth\/login/.test(String(url)) ? reply(200, { ok: true, publicKey: {} }) : reply(401, { ok: false, error: "sign_in", detail: "sign in with your passkey" });
  } });
  await tick();
  assert.equal(await stuck.run(`send("topics/1/reply", { text: "hi" }, "done")`), false);
  assert.match(stuck.el("#toast").textContent, /Not sent: sign in with your passkey/);
});

test("a write gets a challenge for exactly that request and carries the passkey's assertion", async () => {
  const calls = [];
  const fetch = async (url, opt) => {
    if (!opt || opt.method !== "POST") return down();
    calls.push([String(url), opt]);
    return { ok: true, status: 200, json: async () => /auth\/challenge$/.test(String(url)) ? { assertion: true, publicKey: { challenge: "c-1" } } : { ok: true, text: "done" } };
  };
  let asked;
  const page = boot({ fixtures: false, fetch, get: async o => { asked = o; return { toJSON: () => ({ id: "cred", response: { signature: "s" } }) }; } });
  await tick();
  const sent = await page.run(`send("actions/stop-lane", { ticket: "t-49" }, "done", true)`);
  assert.equal(sent.ok, true);
  assert.equal(calls.length, 2);
  const body = JSON.stringify({ ticket: "t-49" });
  assert.equal(calls[0][0], "https://yard.example/auth/challenge");
  assert.deepEqual(JSON.parse(calls[0][1].body), { method: "POST", path: "/api/actions/stop-lane", body });
  assert.equal(JSON.stringify(asked), JSON.stringify({ publicKey: { challenge: "c-1" } }));
  assert.equal(calls[1][0], "https://yard.example/api/actions/stop-lane");
  assert.equal(calls[1][1].body, body);
  assert.deepEqual(JSON.parse(atob(calls[1][1].headers["X-Yard-Assertion"])), { id: "cred", response: { signature: "s" } });
});

test("with signed writes off the write carries the challenge's id and the passkey is not asked for", async () => {
  const calls = [];
  const fetch = async (url, opt) => {
    if (!opt || opt.method !== "POST") return down();
    calls.push([String(url), opt]);
    return { ok: true, status: 200, json: async () => /auth\/challenge$/.test(String(url)) ? { id: "c-9", assertion: false } : { ok: true, text: "done" } };
  };
  const page = boot({ fixtures: false, fetch, get: async () => { throw new Error("the passkey was asked for"); } });
  await tick();
  const sent = await page.run(`send("actions/pause", {}, "done", true)`);
  assert.equal(sent.ok, true);
  assert.equal(calls.length, 2);
  assert.equal(calls[1][0], "https://yard.example/api/actions/pause");
  assert.equal(calls[1][1].headers["X-Yard-Challenge"], "c-9");
  assert.equal(calls[1][1].headers["X-Yard-Assertion"], undefined);
});

test("a 409 confirm names its reasons and, once confirmed, is sent again with confirm and a new challenge", async () => {
  const calls = [];
  let n = 0;
  const fetch = async (url, opt) => {
    if (!opt || opt.method !== "POST") return down();
    calls.push([String(url).replace("https://yard.example/", ""), opt]);
    if (/auth\/challenge$/.test(String(url))) return { ok: true, status: 200, json: async () => ({ id: `c-${++n}`, assertion: false }) };
    const body = JSON.parse(opt.body);
    return body.confirm
      ? { ok: true, status: 200, json: async () => ({ ok: true, text: "resumed" }) }
      : { ok: false, status: 409, json: async () => ({ ok: false, error: "confirm", detail: ["The base branch of widgets is red"] }) };
  };
  const page = boot({ fixtures: false, fetch });
  let shown;
  page.ctx.confirm = text => { shown = text; return true; };
  await tick();
  const sent = await page.run(`send("actions/resume", {}, "done", true)`);
  assert.equal(sent.ok, true);
  assert.match(shown, /The base branch of widgets is red/);
  assert.deepEqual(calls.map(c => c[0]), ["auth/challenge", "api/actions/resume", "auth/challenge", "api/actions/resume"]);
  assert.deepEqual(JSON.parse(calls[3][1].body), { confirm: true });
  assert.equal(calls[3][1].headers["X-Yard-Challenge"], "c-2");
});

test("the pause and resume buttons send at one press, with no sheet; a 409 confirm is what asks", async () => {
  const calls = [];
  const fetch = async (url, opt) => {
    if (!opt || opt.method !== "POST") return down();
    calls.push(String(url).replace("https://yard.example/", ""));
    if (/auth\/challenge$/.test(String(url))) return { ok: true, status: 200, json: async () => ({ id: `c-${calls.length}`, assertion: false }) };
    return { ok: true, status: 200, json: async () => ({ ok: true, text: "done" }) };
  };
  const page = boot({ fixtures: false, fetch });
  page.ctx.confirm = () => { throw new Error("asked to confirm with nothing to confirm"); };
  await tick();
  await page.click({ dataset: { action: "pause" }, disabled: false });
  assert.deepEqual(calls, ["auth/challenge", "api/actions/pause"]);
  assert.doesNotMatch(page.el("#sheet-body").innerHTML, /Confirm/);
  await page.click({ dataset: { action: "resume" }, disabled: false });
  assert.deepEqual(calls.slice(2), ["auth/challenge", "api/actions/resume"]);
});

test("a write the passkey does not sign is not sent", async () => {
  const refusals = [
    [async () => { throw new Error("The operation was cancelled"); }, { ok: true, status: 200, json: async () => ({ assertion: true, publicKey: {} }) }, /Not sent: The operation was cancelled/],
    [undefined, { ok: false, status: 409, json: async () => ({ ok: false, error: "no passkey is registered" }) }, /Not sent: no passkey is registered/]
  ];
  for (const [get, challenge, shown] of refusals) {
    const posts = [];
    const page = boot({ fixtures: false, get, fetch: async (url, opt) => { if (!opt || opt.method !== "POST") return down(); posts.push(String(url)); return challenge; } });
    await tick();
    assert.equal(await page.run(`send("actions/pause", {}, "done", true)`), false);
    assert.deepEqual(posts, ["https://yard.example/auth/challenge"]);
    assert.match(page.el("#toast").textContent, shown);
  }
});

test("the confirm sheet does not say a passkey is required: the page does not know the setting", async () => {
  const page = boot({ fixtures: true, fetch: down });
  await tick();
  page.run(`openSheet("<h3>Pause launching</h3>", () => true, "Confirm")`);
  assert.match(page.el("#sheet-body").innerHTML, /Keep list/);
  assert.doesNotMatch(page.el("#sheet-body").innerHTML, /Passkey required|device asks for your passkey when you confirm|, as signed/);
  assert.doesNotMatch(page.el("#sheet-body").innerHTML, /later slice/);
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

/* A fetch over fixtures/*.json for the real api/ paths; `over` maps a path to a reply (or a function), else the fixture. */
const fixtureFetch = over => async url => {
  const name = url.replace(/^api\//, "");
  if (name in over) return over[name]();
  const file = path.join(__dirname, "fixtures", name.startsWith("topics?") ? "topics.json" : `${name}.json`);
  const body = name.startsWith("topics?") ? JSON.stringify({ topics: [], next_before: null }) : fs.readFileSync(file, "utf8");
  return { ok: true, status: 200, text: async () => body };
};

test("leaving a detail that failed to load clears its error from the footer", async () => {
  const page = boot({ fixtures: false, hash: "#tickets/t/t-999", fetch: fixtureFetch({ "tickets/t-999": down }) });
  await tick(); await tick();
  assert.match(page.el("#foot").textContent, /Could not reach/);
  page.go("tickets");
  for (let i = 0; i < 5; i++) await tick();
  await page.run("refresh()");
  assert.doesNotMatch(page.el("#foot").textContent, /Could not reach/);
});

test("a topic that closes after Show older does not drop another closed topic", async () => {
  let closed = closedTopics(25, { ticket: null });
  const reply = url => {
    const q = new URLSearchParams(url.split("?")[1]);
    const before = q.get("before");
    const all = closed.slice().sort((a, b) => b.closed_post - a.closed_post).filter(t => !before || t.closed_post < Number(before));
    const pg = all.slice(0, 20);
    return { ok: true, status: 200, text: async () => JSON.stringify({ topics: pg, next_before: all.length > 20 ? pg[19].closed_post : null }) };
  };
  const page = boot({ fixtures: false, hash: "#needs/archive/closed", fetch: async url => /^api\/topics\?state=closed/.test(url) ? reply(url) : fixtureFetch({})(url) });
  await tick(); await tick();
  const first = page.run('data["topics?state=closed"]');
  await page.click({ dataset: { older: String(first.next_before) } });
  assert.equal(page.run("older.length"), 5);
  closed = [...closed, ...closedTopics(1, { id: 5000, title: "newest", closed_post: 9500 })];
  await page.run("refresh()");
  const shown = new Set(page.run('data["topics?state=closed"].topics.concat(older).map(t => t.id)'));
  assert.equal(shown.size, 26);
  assert.equal(page.run('data["topics?state=closed"].topics.concat(older)').length, 26);
});

test("a fetch that never completes becomes an error in the footer", async () => {
  const never = (url, opt) => new Promise((_, rej) => opt.signal.addEventListener("abort", () => rej(opt.signal.reason)));
  const page = boot({ fixtures: false, fetch: never });
  await tick();
  assert.ok(page.timeouts.length > 0 && page.timeouts.every(t => t.ms === 8000));
  page.timeouts.forEach(t => t.abort());
  await tick(); await tick();
  assert.equal(page.run('errors["needs-you"]'), "timed out");
  assert.match(page.el("#foot").textContent, /Could not reach yardd/);
});

/* An archive of 25 closed topics served by a fake yardd; `hold` can stall the page below a cursor. */
function archive(hold) {
  const st = { closed: closedTopics(25, { ticket: null }), fail: false };
  const fetch = async url => {
    if (!/^api\/topics\?state=closed/.test(url)) return fixtureFetch({})(url);
    const before = new URLSearchParams(url.split("?")[1]).get("before");
    if (before && hold) await hold(before);
    if (before && st.fail) return { ok: false, status: 500, text: async () => "" };
    const all = st.closed.slice().sort((a, b) => b.closed_post - a.closed_post).filter(t => !before || t.closed_post < Number(before));
    const pg = all.slice(0, 20);
    return { ok: true, status: 200, text: async () => JSON.stringify({ topics: pg, next_before: all.length > 20 ? pg[19].closed_post : null }) };
  };
  return { st, fetch };
}
const shownClosed = page => page.run('data["topics?state=closed"].topics.concat(older).map(t => t.id)');

test("a failed fetch while rebuilding the older pages shows in the footer and is retried", async () => {
  const { st, fetch } = archive();
  const page = boot({ fixtures: false, hash: "#needs/archive/closed", fetch });
  await tick(); await tick();
  await page.click({ dataset: { older: String(page.run('data["topics?state=closed"].next_before')) } });
  st.closed = [...st.closed, ...closedTopics(1, { id: 5000, closed_post: 9500 })];
  st.fail = true;
  await page.run("refresh()");
  assert.match(page.el("#foot").textContent, /Could not reach yardd/);
  assert.equal(new Set(shownClosed(page)).size, 25);
  st.fail = false;
  await page.run("refresh()");
  assert.doesNotMatch(page.el("#foot").textContent, /Could not reach/);
  assert.equal(new Set(shownClosed(page)).size, 26);
});

test("Show older that lands while the older pages are rebuilt is not lost", async () => {
  let release;
  const gate = new Promise(r => { release = r; });
  let held = 0;
  const { st, fetch } = archive(async () => { if (++held === 2) await gate; });   // 1: the first Show older; 2: the rebuild
  const page = boot({ fixtures: false, hash: "#needs/archive/closed", fetch });
  await tick(); await tick();
  st.closed = closedTopics(125, { ticket: null }).map((t, i) => ({ ...t, closed_post: 9000 - i }));   // closed_post must be unique
  await page.run("refresh()");
  const show = () => page.click({ dataset: { older: String(page.run("older.next === undefined ? data['topics?state=closed'].next_before : older.next")) } });
  await show();
  st.closed = [...st.closed, ...closedTopics(1, { id: 5000, closed_post: 9500 })];
  const refreshing = page.run("refresh()");   // its rebuild stalls on the gate
  while (held < 2) await tick();
  await show(); await show();   // two more pages land during the rebuild
  release();
  await refreshing;
  await page.run("refresh()");
  const want = st.closed.slice().sort((a, b) => b.closed_post - a.closed_post).slice(0, 81).map(t => t.id);   // the new topic, 20 + 3 pages of 20
  const got = new Set(shownClosed(page));
  assert.deepEqual(want.filter(id => !got.has(id)), []);
});

/* Makes a region's querySelector find only a button, link or field that its innerHTML draws, so a test cannot pass on an element the page never drew. */
const strict = (page, ...regions) => regions.forEach(r => {
  const [region, content = region] = r.split("|");   // "#detail-body|#detail .screen": the stub holds the body in a separate element
  const e = page.el(region), c = page.el(content);
  e.querySelector = sel => {
    const want = [...sel.matchAll(/\[([\w-]+)(?:="([^"]*)")?\]/g)].map(m => m[2] === undefined ? `${m[1]}=` : `${m[1]}="${m[2]}"`);
    const tags = c.innerHTML.match(/<(?:button|a|textarea|input)\b[^>]*>/g) || [];   // only something that can take focus
    return tags.some(t => want.every(w => t.includes(w))) ? page.el(sel) : null;
  };
});
const settle = async () => { for (let i = 0; i < 5; i++) await tick(); };

test("a segment, a tab and an activity filter keep keyboard focus through the re-render they cause", async () => {
  for (const [hash, dataset, sel] of [["#tickets", { seg: "parked" }, '[data-seg="parked"]'], ["#activity", { filter: "parks" }, '[data-filter="parks"]'],
    ["#needs", { tab: "roles" }, '[data-tab="roles"]']]) {
    const page = boot({ fixtures: true, fetch: fromFixtures, hash });
    await settle();
    strict(page, "#main", "#tabbar");
    const pressed = { dataset };
    page.document.activeElement = pressed;
    await page.click(pressed);
    if (dataset.tab) { page.go(dataset.tab); await settle(); }   // a tab click sets the hash; the hashchange redraws
    assert.ok(page.el(sel).focused >= 1, `${sel} got focus back`);
  }
});

test("a poll's re-render puts focus back on a list row, and leaves focus in the detail alone", async () => {
  const page = boot({ fixtures: true, fetch: fromFixtures, hash: "#needs" });
  await settle();
  strict(page, "#main", "#tabbar");
  page.document.activeElement = { dataset: { open: "topic", id: "2" } };
  page.run("render()");
  assert.equal(page.el('[data-open="topic"][data-id="2"]').focused, 1);
  page.el("#main").contains = () => false; page.el("#tabbar").contains = () => false;   // focus is in the detail pane
  page.document.activeElement = { dataset: { open: "topic", id: "1" } };
  page.run("render()");
  assert.equal(page.el('[data-open="topic"][data-id="1"]').focused, undefined);
});

test("the detail pane keeps focus on its buttons and links through a poll's redraw", async () => {
  const page = boot({ fixtures: true, fetch: fromFixtures, hash: "#tickets/t/t-44" });   // in flight, with a PR
  await settle();
  strict(page, "#detail-body|#detail .screen");
  for (const [active, sel] of [[{ dataset: { action: "stop-lane", lane: "t-44" } }, '[data-action="stop-lane"][data-lane="t-44"]'],
    [{ dataset: { ext: "PR #49" }, getAttribute: () => "https://github.com/example/yard/pull/49" }, '[data-ext="PR #49"][href="https://github.com/example/yard/pull/49"]']]) {
    page.document.activeElement = active;
    page.run("renderDetail(false)");
    assert.equal(page.el(sel).focused, 1, `${sel} got focus back`);
  }
});

test("Show older keeps focus although its cursor changes", async () => {
  const closed = closedTopics(25);
  const page = boot({ fixtures: true, fetch: async url => /topics\.json/.test(url) ? { ok: true, status: 200, text: async () => JSON.stringify({ topics: closed }) } : down(), hash: "#needs/archive/closed" });
  await settle();
  strict(page, "#detail-body|#detail .screen");
  assert.match(page.el("#detail .screen").innerHTML, /data-older="/);
  page.document.activeElement = { dataset: { older: "stale-cursor" } };
  page.run("renderDetail(false)");
  assert.equal(page.el("[data-older]").focused, 1);
});

test("a failed poll that fails the same way again does not redraw", async () => {
  const page = boot({ fixtures: false, fetch: down });
  await tick();
  assert.equal(await page.run('load("needs-you")'), false);   // the boot refresh already saw HTTP 404
  assert.equal(page.run("errors['needs-you']"), "HTTP 404");
  page.run("delete errors['needs-you']");
  assert.equal(await page.run('load("needs-you")'), true);    // a new message is news
});

test("on a phone the list and tab bar under an open detail are inert", async () => {
  const page = boot({ fixtures: true, fetch: down, wide: false });
  await tick();
  page.go("needs/topic/1");
  assert.equal(page.el(".app").inert, true);
  assert.equal(page.el("nav.tabs").inert, true);
  page.resize(true);
  assert.equal(page.el(".app").inert, false);
  assert.equal(page.el("nav.tabs").inert, false);
  page.resize(false);
  assert.equal(page.el(".app").inert, true);
  page.go("needs");
  assert.equal(page.el(".app").inert, false);
  assert.equal(page.el("nav.tabs").inert, false);
});

const fixtureJSON = name => JSON.parse(fs.readFileSync(path.join(__dirname, "fixtures", name), "utf8"));
/* The data-part sections of a ticket page, in the order of the parsed tree (the page's own parser, below). */
const parts = html => parseHtml(html).kids.filter(n => n.attrs["data-part"]).map(n => n.attrs["data-part"]);

test("a ticket page leads with its problem and outcome and ends with its steps, closed unless parked", async () => {
  const page = boot({ fixtures: true, fetch: down });
  await tick();
  /* Through renderDetail, the path the app takes: what the test reads is what was mounted in the detail pane. */
  const view = (t, open, closed) => {
    const id = JSON.stringify(t.id);
    page.el("#detail .screen").innerHTML = "";
    page.run(`state.detail = { kind: "t", id: ${id} };
      data["tickets/" + ${id}] = ${JSON.stringify(t)};
      data["topics?state=open&ticket=" + ${id}] = ${JSON.stringify(open)};
      data["topics?state=closed&ticket=" + ${id}] = ${JSON.stringify(closed)};
      renderDetail(true)`);
    return page.el("#detail .screen").innerHTML;
  };
  const before = (html, ...marks) => marks.slice(1).forEach((m, i) => assert.ok(html.indexOf(marks[i]) >= 0 && html.indexOf(marks[i]) < html.indexOf(m), `${marks[i]} before ${m}`));
  const t44 = fixtureJSON("tickets/t-44.json");
  const html = view(t44, { topics: [] }, { topics: closedTopics(1, { ticket: "t-44" }), next_before: null });
  assert.deepEqual(parts(html), ["problem", "after", "done-when", "review", "decisions", "topics", "steps"]);
  assert.match(html, /<details class="card" data-part="steps"><summary>/);   // in flight: closed
  before(html, `class="qtitle">${page.run(`esc(${JSON.stringify(t44.title)})`)}<`, `class="pos`, 'data-part="problem"');   // title, then position, then Problem
  const t49 = fixtureJSON("tickets/t-49.json");
  const parked = view(t49, { topics: [] }, { topics: [], next_before: null });
  assert.deepEqual(parts(parked), ["intro", "review", "decisions", "steps"]);
  assert.match(parked, /data-part="steps" open>/);
  before(parked, `class="qtitle">${page.run(`esc(${JSON.stringify(t49.title)})`)}<`, `class="pos`, "Parked</h3>", 'data-part="intro"');   // the park before what it is for
});

/* A small parser for the page's own markup: the tree of tags with their attributes, so a test reads the order and nesting the browser would build. */
function parseHtml(html) {
  const root = { tag: "#root", attrs: {}, kids: [] }, stack = [root];
  const VOID = new Set(["br", "hr", "img", "input", "path", "circle", "rect"]);
  for (const m of html.matchAll(/<(\/?)([a-z0-9]+)((?:\s+[a-z-]+(?:="[^"]*")?)*)\s*(\/?)>/g)) {
    const [, closing, tag, raw, selfClosing] = m;
    if (closing) { while (stack.length > 1 && stack.pop().tag !== tag); continue; }
    const attrs = {};
    for (const a of raw.matchAll(/([a-z-]+)(?:="([^"]*)")?/g)) attrs[a[1]] = a[2] ?? "";
    const node = { tag, attrs, kids: [] };
    stack.at(-1).kids.push(node);
    if (!VOID.has(tag) && !selfClosing) stack.push(node);
  }
  return root;
}

test("the ticket page drawn into the detail pane has its sections in order, and Steps open only while parked", async () => {
  const page = boot({ fixtures: true, fetch: fromFixtures, hash: "#tickets" });
  for (let i = 0; i < 5; i++) await tick();
  const sections = async id => {
    page.go(`tickets/t/${id}`);
    for (let i = 0; i < 5; i++) await tick();
    const screen = parseHtml(page.el("#detail .screen").innerHTML);
    const parts = screen.kids.filter(n => n.attrs["data-part"]);
    return { order: parts.map(n => n.attrs["data-part"]), steps: parts.find(n => n.attrs["data-part"] === "steps") };
  };
  const flight = await sections("t-44");
  assert.deepEqual(flight.order, ["problem", "after", "done-when", "review", "decisions", "steps"]);
  assert.equal(flight.steps.tag, "details");
  assert.equal("open" in flight.steps.attrs, false);
  const parked = await sections("t-49");
  assert.deepEqual(parked.order, ["intro", "review", "decisions", "topics", "steps"]);
  assert.equal(parked.steps.tag, "details");
  assert.equal("open" in parked.steps.attrs, true);
});

test("a ticket with no topic shows no Topics section", async () => {
  const page = boot({ fixtures: true, fetch: down });
  await tick();
  page.run(`state.detail = { kind: "t", id: "t-41" }`);
  const html = page.run(`ticketView(${JSON.stringify(fixtureJSON("tickets/t-41.json"))}, [{ topics: [] }, { topics: [], next_before: null }])`);
  assert.doesNotMatch(html, /Topics/);
});

test("a ticket without Problem or After this shows its intro, or says it does not say what it is for", async () => {
  const page = boot({ fixtures: true, fetch: down });
  await tick();
  page.run(`state.detail = { kind: "t", id: "t-56" }`);
  const view = t => page.run(`ticketView(${JSON.stringify(t)}, [{ topics: [] }, { topics: [], next_before: null }])`);
  const t56 = fixtureJSON("tickets/t-56.json");
  assert.match(view(t56), /Pane titles drift after a rename/);
  assert.match(view({ ...t56, intro: null }), /This ticket does not say what it is for/);
});

test("the review reads as a sentence, and a ticket not reviewed says so", async () => {
  const page = boot({ fixtures: true, fetch: down });
  const r = { tier: "deep", tier_words: "thorough", reviewers: ["GPT-6.1 Terra"], round: 2, findings_open: 1, findings_closed: 2 };
  assert.equal(page.run(`reviewSentence(${JSON.stringify(r)})`), "Reviewed by GPT-6.1 Terra (thorough): 3 findings, 2 fixed, 1 open. Round 2.");
  assert.equal(page.run("reviewSentence(null)"), "Not reviewed yet.");
});

test("a decision row puts its text first, then who and when; a replaced one waits behind Show replaced", async () => {
  const page = boot({ fixtures: true, fetch: down });
  await tick();
  page.run(`state.detail = { kind: "t", id: "t-44" }`);
  const html = page.run(`ticketView(${JSON.stringify(fixtureJSON("tickets/t-44.json"))}, [{ topics: [] }, { topics: [], next_before: null }])`);
  const [live, hidden] = html.split('<details class="replaced">');
  assert.match(live, /<div class="dtext">Replay sends events oldest first, one batch per 500 events\.<\/div>\s*<div class="meta">flywheel, ratified by switchyard, /);
  assert.match(live, /D-44-3/);
  assert.doesNotMatch(live, /one batch per 200 events/);
  assert.match(hidden, /<summary>Show replaced \(1\)<\/summary>[\s\S]*one batch per 200 events[\s\S]*replaced by D-44-3/);
});

test("System is a set of cards, and Activity filters by alert and main with no CI chip", async () => {
  const page = boot({ fixtures: true, fetch: down });
  const sys = page.run(`SCREENS.system(${JSON.stringify(fixtureJSON("system.json"))})`);
  assert.match(sys, /^<div class="system"><section>/);
  assert.equal((sys.match(/<section>/g) || []).length, 5);
  const act = fixtureJSON("activity.json");
  assert.ok(!act.items.some(a => a.kind === "ci"));
  const html = page.run(`SCREENS.activity(${JSON.stringify(act)})`);
  assert.match(html, /data-filter="alerts"/);
  assert.match(html, /data-filter="main"/);
  assert.match(html, /data-filter="ci"/);
  page.run(`state.afilter = "main"`);
  const main = page.run(`SCREENS.activity(${JSON.stringify(act)})`);
  assert.match(main, /Main on yard red/);
  assert.doesNotMatch(main, /merged, PR/);
});

test("a yardd alert opens its ticket, not a role, and the CI filter reads every row", async () => {
  const urls = [];
  const page = boot({ fixtures: true, fetch: async url => { urls.push(String(url)); return fromFixtures(url); }, hash: "#activity" });
  for (let i = 0; i < 5; i++) await tick();
  const alert = { at: 5, kind: "alert", source: "yardd", ticket: "t-41", text: null, post: { at: 5, id: 90, kind: "alert", sender: "yardd", ticket: "t-41", lines: ["t-41 PR #1 can merge only past a red check"], decision: null } };
  const html = page.run(`SCREENS.activity({ items: [${JSON.stringify(alert)}] })`);
  assert.match(html, /data-open="t" data-id="t-41"/);
  assert.doesNotMatch(html, /data-open="r" data-id="yardd"/);

  assert.doesNotMatch(page.el("#main").innerHTML, /pushed; CI starts/);
  await page.click({ dataset: { filter: "ci" } });
  for (let i = 0; i < 5; i++) await tick();
  assert.ok(urls.some(u => /activity-all\.json$/.test(u)), urls.join(" "));
  assert.match(page.el("#main").innerHTML, /pushed; CI starts/);
  await page.click({ dataset: { filter: "all" } });
  for (let i = 0; i < 5; i++) await tick();
  assert.doesNotMatch(page.el("#main").innerHTML, /pushed; CI starts/);
});

(async () => {
  let failed = 0;
  for (const [name, fn] of cases) {
    try { await fn(); } catch (e) { failed++; console.error(`app.test.js: FAIL ${name}\n  ${e.message}`); }
  }
  if (failed) process.exit(1);
  console.log(`app.test.js: ${cases.length} cases pass`);
})();
