"use strict";
/* Runs app.js against a stub page, with no browser and no dependency. Run by check.sh. */
const vm = require("node:vm");
const fs = require("node:fs");
const path = require("node:path");
const assert = require("node:assert/strict");

const src = fs.readFileSync(path.join(__dirname, "app.js"), "utf8");

/* A page whose elements are made on first use, one per selector. */
function boot({ fixtures, fetch, get }) {
  const els = {}, listeners = {}, store = new Map();
  const el = sel => els[sel] || (els[sel] = {
    sel, innerHTML: "", textContent: "", value: "", hidden: false, open: false, disabled: false, dataset: {}, style: {},
    classList: { toggle() {} }, setAttribute() {}, focus() {}, showModal() {}, close() {}
  });
  const document = {
    title: "", hidden: false, activeElement: null, body: { style: {} },
    querySelector: el, querySelectorAll: () => [], contains: () => true,
    addEventListener: (n, f) => { listeners[n] = f; }
  };
  const ctx = vm.createContext({
    document, URLSearchParams, JSON, Promise, Date, setTimeout, clearTimeout, console,
    location: { search: fixtures ? "?fixtures=1" : "", href: "https://yard.example/" }, setInterval() {}, fetch, URL, btoa,
    /* A browser with a passkey: `get` stands in for the device's prompt. */
    PublicKeyCredential: { parseRequestOptionsFromJSON: o => o },
    navigator: { credentials: { get: get || (async () => ({ toJSON: () => ({ id: "cred" }) })) } },
    localStorage: { getItem: k => store.get(k) ?? null, setItem: (k, v) => store.set(k, v), removeItem: k => store.delete(k) }
  });
  vm.runInContext(src, ctx);
  const run = code => vm.runInContext(code, ctx);
  const click = async button => listeners.click({ target: { closest: () => button }, preventDefault() {} });
  return { el, run, click, input: target => listeners.input({ target }), document, store };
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

test("a write gets a challenge for exactly that request and carries the passkey's assertion", async () => {
  const calls = [];
  const fetch = async (url, opt) => {
    if (!opt || opt.method !== "POST") return down();
    calls.push([String(url), opt]);
    return { ok: true, status: 200, json: async () => /auth\/challenge$/.test(String(url)) ? { publicKey: { challenge: "c-1" } } : { ok: true, text: "done" } };
  };
  let asked;
  const page = boot({ fixtures: false, fetch, get: async o => { asked = o; return { toJSON: () => ({ id: "cred", response: { signature: "s" } }) }; } });
  await tick();
  const sent = await page.run(`send("actions/stop-lane", { ticket: "t-49" }, "done")`);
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

test("a write the passkey does not sign is not sent", async () => {
  const refusals = [
    [async () => { throw new Error("The operation was cancelled"); }, { ok: true, status: 200, json: async () => ({ publicKey: {} }) }, /Not sent: The operation was cancelled/],
    [undefined, { ok: false, status: 409, json: async () => ({ ok: false, error: "no passkey is registered" }) }, /Not sent: no passkey is registered/]
  ];
  for (const [get, challenge, shown] of refusals) {
    const posts = [];
    const page = boot({ fixtures: false, get, fetch: async (url, opt) => { if (!opt || opt.method !== "POST") return down(); posts.push(String(url)); return challenge; } });
    await tick();
    assert.equal(await page.run(`send("actions/pause", {}, "done")`), false);
    assert.deepEqual(posts, ["https://yard.example/auth/challenge"]);
    assert.match(page.el("#toast").textContent, shown);
  }
});

test("the confirm sheet asks for the passkey", async () => {
  const page = boot({ fixtures: true, fetch: down });
  await tick();
  page.run(`openSheet("<h3>Pause launching</h3>", () => true, "Confirm")`);
  assert.match(page.el("#sheet-body").innerHTML, /Passkey required/);
  assert.match(page.el("#sheet-body").innerHTML, /asks for your passkey when you confirm/);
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

(async () => {
  let failed = 0;
  for (const [name, fn] of cases) {
    try { await fn(); } catch (e) { failed++; console.error(`app.test.js: FAIL ${name}\n  ${e.message}`); }
  }
  if (failed) process.exit(1);
  console.log(`app.test.js: ${cases.length} cases pass`);
})();
