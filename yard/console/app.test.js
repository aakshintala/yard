"use strict";
/* Runs app.js against a stub page, with no browser and no dependency. Run by check.sh. */
const vm = require("node:vm");
const fs = require("node:fs");
const path = require("node:path");
const assert = require("node:assert/strict");

const src = fs.readFileSync(path.join(__dirname, "app.js"), "utf8");
const markdownSrc = fs.readFileSync(path.join(__dirname, "vendor", "markdown-it.min.js"), "utf8");

/* A page whose elements are made on first use, one per selector. `touch`: a coarse pointer, as a phone has. */
function boot({ fixtures, fetch, get, hash = "", wide = false, touch = false, standalone = false, now = null, globals = {}, createElement = () => ({}), store = new Map() }) {
  const els = {}, listeners = {}, winListeners = {}, timeouts = [];   // timeouts: each AbortSignal.timeout asked for, to fire by hand
  let isWide = wide;
  const classes = () => { const set = new Set(); return { set, toggle(c, on) { (on === undefined ? !set.has(c) : on) ? set.add(c) : set.delete(c); }, contains: c => set.has(c) }; };
  const el = sel => els[sel] || (els[sel] = {
    sel, innerHTML: "", textContent: "", value: "", hidden: false, open: false, disabled: false, dataset: {}, style: {},
    classList: classes(), setAttribute() {}, getAttribute() { return null; }, focus() { this.focused = (this.focused || 0) + 1; }, showModal() { this.open = true; }, close() { this.open = false; },
    click() { this.clicked = (this.clicked || 0) + 1; }, scrollIntoView() {}, contains: () => true, querySelector: el
  });
  const document = {
    title: "", hidden: false, activeElement: null, body: { style: {}, classList: classes() },
    querySelector: el, querySelectorAll: () => [], contains: () => true, createElement,
    addEventListener: (n, f) => { listeners[n] = f; }
  };
  const ctx = vm.createContext({
    document, URLSearchParams, JSON, Promise, Date: now == null ? Date : class extends Date { constructor(...a) { super(...(a.length ? a : [now])); } static now() { return now; } }, setTimeout, clearTimeout, console, TextEncoder,
    location: { search: fixtures ? "?fixtures=1" : "", hash, href: "https://yard.example/" },
    window: { addEventListener: (n, f) => { winListeners[n] = f; }, scrollTo() {}, matchMedia: q => ({ matches: /display-mode/.test(q) ? standalone : /pointer/.test(q) ? touch : isWide }) },
    setInterval() {}, fetch, URL, btoa, AbortSignal: { timeout: ms => { const c = new AbortController(); timeouts.push({ ms, abort: () => c.abort(new Error("timed out")) }); return c.signal; } },
    /* A browser with a passkey: `get` stands in for the device's prompt. */
    PublicKeyCredential: { parseRequestOptionsFromJSON: o => o },
    navigator: { credentials: { get: get || (async () => ({ toJSON: () => ({ id: "cred" }) })) } },
    localStorage: { getItem: k => store.get(k) ?? null, setItem: (k, v) => store.set(k, v), removeItem: k => store.delete(k) },
    ...globals
  });
  vm.runInContext(markdownSrc, ctx);   // index.html loads it before app.js
  vm.runInContext(src, ctx);
  const run = code => vm.runInContext(code, ctx);
  booted.push(run);
  const click = async button => listeners.click({ target: { closest: () => button }, preventDefault() {} });
  const key = (k, mods = {}) => { const e = { key: k, prevented: false, preventDefault() { this.prevented = true; }, ...mods }; listeners.keydown(e); return e; };
  const go = h => { ctx.location.hash = h; winListeners.hashchange(); };
  const resize = w => { isWide = w; winListeners.resize(); };
  const fire = (name, e) => { const ev = { prevented: false, preventDefault() { this.prevented = true; }, ...e }; listeners[name](ev); return ev; };
  /* A press on an element that is no button or link: `at` maps a selector closest() is asked for to what it finds. */
  const press = at => listeners.click({ target: { closest: sel => at[sel] || null }, preventDefault() {} });
  return { el, run, click, press, key, go, ctx, resize, timeouts, fire, input: (target, data, inputType) => listeners.input({ target, data, inputType }), change: target => listeners.change({ target }), document, store };
}
const booted = [];
const tick = () => new Promise(r => setTimeout(r, 0));
const down = async () => ({ ok: false, status: 404, text: async () => "", json: async () => ({}) });
const closedTopics = (n, extra = {}) => Array.from({ length: n }, (_, i) => ({
  id: 1000 + i, kind: "note", at: 1, last_at: 1, from: "owner", to: "surveyor", ticket: null, label: "note", keep_list: false,
  title: `topic ${i}`, state: "closed", owes: null, replies: 0, last: "", closed_at: 5000, closed_by: "owner",
  closed_post: 9000 - ((i * 7) % 45), ...extra   // one closed_at for all, closing-post ids out of topic-id order
}));
const cases = [];
const test = (name, fn) => cases.push([name, fn]);
/* Waits until every page has finished its refresh, not for a count of timers. */
const settle = async () => { do { await tick(); } while (booted.some(run => run("loading || again"))); };
const fixture = name => JSON.parse(fs.readFileSync(path.join(__dirname, "fixtures", name), "utf8"));

test("a shown summary says so when newer posts have come in since it was written", () => {
  const page = boot({ fixtures: true, fetch: down });
  const html = last => page.run(`state.shown.add(7); summaryHtml({ id: 7, last_id: ${last}, posts: [{ id: 5 }], summary: { text: "Where it stands.", upto: 5, at: 1, pending: false, error: null } })`);
  assert.doesNotMatch(html(5), /newer posts/);
  assert.match(html(6), /newer posts it does not cover/);
});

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

test("a General thread whose one tag is the triage role is not Direct and is listed in General (t-439)", async () => {
  const page = boot({ fixtures: true, fetch: down });
  const row = (id, root_tags, triage_note = true) => ({ id, work: null, state: "open", owes: [], members: ["owner", "surveyor"], root_tags, triage_note });
  const all = JSON.stringify({ topics: [row(1, ["surveyor"]), row(2, []), row(3, ["surveyor"], false)] });
  assert.equal(page.run(`isDirect(${JSON.stringify(row(1, ["surveyor"]))})`), false, "tagged triage note: General");
  assert.equal(page.run(`isDirect(${JSON.stringify(row(2, []))})`), true, "untagged: Direct, as before");
  assert.equal(page.run(`isDirect(${JSON.stringify(row(3, ["surveyor"], false))})`), true, "sent to the role and tagging it: still Direct");
  assert.equal(page.run(`isDirect({ work: null, members: ["owner", "surveyor"] })`), true, "a row without root_tags reads as before");
  assert.deepEqual(JSON.parse(page.run(`fixtureThreads("threads?general=1", ${JSON.stringify(all)})`)).topics.map(t => t.id), [1]);
});

test("fixture threads under state=any page by the last post id, newest first, open and closed together", async () => {
  const page = boot({ fixtures: true, fetch: down });
  const all = JSON.stringify({ topics: closedTopics(45, { members: ["owner"], work: null }).map((t, i) => ({ ...t, state: i % 2 ? "open" : "closed", last_id: 5000 + ((i * 7) % 45) })) });
  const seen = [];
  let before = "";
  for (let i = 0; i < 5; i++) {
    const r = JSON.parse(page.run(`fixtureThreads(${JSON.stringify("topics?all=1&state=any" + before)}, ${JSON.stringify(all)})`));
    assert.ok(r.topics.length <= 20);
    seen.push(...r.topics.map(t => t.last_id));
    if (r.next_before == null) break;
    before = `&before=${r.next_before}`;
  }
  assert.equal(new Set(seen).size, 45);
  assert.deepEqual(seen, [...seen].sort((a, b) => b - a));
});

test("Show older reports an HTTP error and a malformed body, and does not throw", async () => {
  for (const reply of [{ ok: false, status: 500, text: async () => "{}" }, { ok: true, status: 200, text: async () => "not json" }]) {
    const page = boot({ fixtures: true, fetch: async url => /topics\.json/.test(url) ? reply : down() });
    await tick();
    page.run(`state.open = { kind: "t", id: "t-49" }`);
    await page.click({ dataset: { older: "9000" } });
    assert.match(page.el("#toast").textContent, /Could not load older topics/);
  }
});

test("a ticket page with more than one page of closed topics can show the rest", async () => {
  const closed = closedTopics(25, { ticket: "t-49" });
  const page = boot({ fixtures: true, fetch: async url => /topics\.json/.test(url) ? { ok: true, status: 200, text: async () => JSON.stringify({ topics: closed }) } : down() });
  await tick();
  page.run(`state.open = { kind: "t", id: "t-49" }`);
  const t = { id: "t-49", repo: "fiber", title: "x", position: "p", group: "ready", done_when: [], steps: [], decisions: [] };
  const first = JSON.parse(page.run(`fixtureTopics("topics?state=closed&ticket=t-49", ${JSON.stringify(JSON.stringify({ topics: closed }))})`));
  assert.equal(first.topics.length, 20);
  const html = page.run(`ticketView(${JSON.stringify(t)}, [{ topics: [] }, ${JSON.stringify(first)}])`);
  assert.match(html, /data-older="[0-9]+"/);
  await page.click({ dataset: { older: String(first.next_before) } });
  assert.equal(page.run("older.length"), 5);
  assert.doesNotMatch(page.run(`ticketView(${JSON.stringify(t)}, [{ topics: [] }, ${JSON.stringify(first)}])`), /data-older/);
});

test("a park topic the owner owes offers unpark and move; each is a signed write behind a sheet", async () => {
  const park = `{ id: 7, kind: "park", state: "open", from: "yardd", to: "owner", owes: ["owner"], title: "t-5 parked", ticket: "t-5", label: "yard",
    keep_list: false, question: null, replies: 0, posts: [], members: ["owner", "yardd"], work: null, summary: null, continues: null,
    continued_in: [], reading: [] }`;
  const shown = page => page.run(`topicView(${park})`);
  const sent = [];
  let blocked = true;
  const page = boot({ fixtures: false, get: async () => ({ toJSON: () => ({ id: "cred" }) }), fetch: async (url, opt) => {
    if (!opt || opt.method !== "POST") return down();
    if (/auth\/challenge$/.test(String(url))) return { ok: true, status: 200, json: async () => ({ assertion: true, publicKey: { challenge: "c" } }) };
    const body = JSON.parse(opt.body);
    sent.push([String(url).replace("https://yard.example/", ""), body, !!opt.headers["X-Yard-Assertion"]]);
    if (/unpark$/.test(String(url)) && blocked && !body.confirm)
      return { ok: false, status: 409, json: async () => ({ ok: false, error: "confirm", detail: ["t-5 is blocked on t-4, which is open"] }) };
    return { ok: true, status: 200, json: async () => ({ ok: true, text: "done" }) };
  } });
  await tick();
  assert.match(shown(page), /data-unpark="7">Let it continue</);
  assert.match(shown(page), /data-parkmove="7">Hand to a role</);
  assert.match(shown(page), /Let it continue: it runs again from where it stopped[^<]*Hand to a role: the stop and this thread go to the role you pick/);
  assert.doesNotMatch(page.run(`topicView(Object.assign(${park}, { owes: ["flywheel"] }))`), /data-unpark/);
  assert.doesNotMatch(page.run(`topicView(Object.assign(${park}, { kind: "note" }))`), /data-unpark/);
  page.run(`data["topics/7"] = ${park}; data.roles = { roles: [{ name: "surveyor" }, { name: "flywheel" }] }`);
  await page.click({ dataset: { unpark: "7" }, disabled: false });
  assert.match(page.el("#sheet-body").innerHTML, /Keep list/);
  page.el("#unpark-note").value = "go on";
  await page.click({ dataset: { sheet: "ok" }, disabled: false });
  assert.match(page.el("#unpark-confirm").innerHTML, /blocked on t-4/);
  assert.equal(page.el('#sheet [data-sheet="ok"]').textContent, "Unpark anyway");
  await page.click({ dataset: { sheet: "ok" }, disabled: false });
  await page.click({ dataset: { parkmove: "7" }, disabled: false });
  assert.match(page.el("#sheet-body").innerHTML, /value="surveyor"/);
  assert.doesNotMatch(page.el("#sheet-body").innerHTML, /value="owner"/);
  page.el('input[name="pick"]:checked').value = "surveyor";
  page.el("#park-why").value = "";
  await page.click({ dataset: { sheet: "ok" }, disabled: false });   // no why: not sent
  page.el("#park-why").value = "yours to rule";
  await page.click({ dataset: { sheet: "ok" }, disabled: false });
  assert.deepEqual(sent, [
    ["api/tickets/t-5/unpark", { note: "go on", topic: 7 }, true],
    ["api/tickets/t-5/unpark", { note: "go on", confirm: true, topic: 7 }, true],
    ["api/tickets/t-5/park-move", { to: "surveyor", why: "yours to rule", topic: 7 }, true],
  ]);
});

test("a workflow_edit park offers no bare continue: a held push is sent back with a ruling, a close's is only handed on", async () => {
  const park = offer => `{ id: 7, kind: "park", state: "open", from: "yardd", to: "owner", owes: ["owner"], title: "t-5 parked", ticket: "t-5", label: "yard",
    keep_list: false, question: null, replies: 0, posts: [], members: ["owner", "yardd"], work: null, summary: null, continues: null,
    continued_in: [], reading: [], park_offer: "${offer}" }`;
  const sent = [];
  const page = boot({ fixtures: false, get: async () => ({ toJSON: () => ({ id: "cred" }) }), fetch: async (url, opt) => {
    if (!opt || opt.method !== "POST") return down();
    if (/auth\/challenge$/.test(String(url))) return { ok: true, status: 200, json: async () => ({ assertion: true, publicKey: { challenge: "c" } }) };
    sent.push([String(url).replace("https://yard.example/", ""), JSON.parse(opt.body)]);
    return { ok: true, status: 200, json: async () => ({ ok: true, text: "done" }) };
  } });
  await tick();
  const push = page.run(`topicView(${park("push")})`);
  assert.doesNotMatch(push, /Let it continue/);
  assert.match(push, /needs the workflows permission/);
  assert.match(push, /data-unpark="7" data-ruling="1">Send back without the workflow change</);
  assert.match(push, /data-parkmove="7">Hand to a role</);
  const close = page.run(`topicView(${park("close")})`);
  assert.doesNotMatch(close, /Let it continue|Send back|data-unpark/);
  assert.match(close, /refs\/yard\/closed\/t-5/);
  assert.match(close, /data-parkmove="7">Hand to a role</);
  const unknown = page.run(`topicView(${park("unknown")})`);
  assert.doesNotMatch(unknown, /Let it continue|Send back|data-unpark/);
  assert.match(unknown, /data-parkmove="7">Hand to a role</);
  assert.match(page.run(`topicView(${park("plain")})`), /data-unpark="7">Let it continue</);
  page.run(`data["topics/7"] = ${park("push")}`);
  await page.click({ dataset: { unpark: "7", ruling: "1" }, disabled: false });
  assert.match(page.el("#sheet-body").innerHTML, /Ruling/);
  page.el("#unpark-note").value = " ";
  await page.click({ dataset: { sheet: "ok" }, disabled: false });   // no ruling: not sent
  assert.deepEqual(sent, []);
  page.el("#unpark-note").value = "drop the workflow edit";
  await page.click({ dataset: { sheet: "ok" }, disabled: false });
  assert.deepEqual(sent, [["api/tickets/t-5/unpark", { note: "drop the workflow edit", topic: 7 }]]);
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

test("a sign-in from a loopback page names the console's own address in the sheet that opens, and tries no passkey", async () => {
  const calls = [];
  const page = boot({ fixtures: false, fetch: async (url, opt) => {
    if (!opt || opt.method !== "POST") return down();
    calls.push(String(url));
    return { ok: false, status: 401, json: async () => ({ ok: false, error: "sign_in", detail: "sign in" }) };
  } });
  page.run(`var originTarget = async () => "https://box.tail.ts.net/"`);
  const sheet = page.el("#signin");
  let shown = 0;
  sheet.showModal = () => { shown++; };
  assert.equal(await page.run(`send("topics/1/reply", { text: "hi" }, "done")`), false);
  assert.equal(shown, 1);
  assert.match(page.el("#signin-body").innerHTML, /<a href="https:\/\/box\.tail\.ts\.net\/">https:\/\/box\.tail\.ts\.net<\/a>/);
  assert.ok(!calls.some(u => /auth\/login/.test(u)), calls.join());
  // The sheet is in index.html, outside .app's columns, so a covered page and a confirm sheet do not hide it.
  const html = fs.readFileSync(path.join(__dirname, "index.html"), "utf8");
  assert.match(html, /<dialog class="sheet" id="signin"/);
  const app = html.match(/<div class="app"[^>]*>[\s\S]*?\n<\/div>/)[0];
  assert.ok(!app.includes('id="signin"') && !app.includes('id="origin-notice"'), app);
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

test("Pause asks for a reason in a sheet and sends it; Resume sends at one press, and a 409 confirm is what asks", async () => {
  const calls = [];
  const fetch = async (url, opt) => {
    if (!opt || opt.method !== "POST") return down();
    calls.push([String(url).replace("https://yard.example/", ""), opt.body]);
    if (/auth\/challenge$/.test(String(url))) return { ok: true, status: 200, json: async () => ({ id: `c-${calls.length}`, assertion: false }) };
    return { ok: true, status: 200, json: async () => ({ ok: true, text: "done" }) };
  };
  const page = boot({ fixtures: false, fetch });
  page.ctx.confirm = () => { throw new Error("asked to confirm with nothing to confirm"); };
  await tick();
  await page.click({ dataset: { action: "pause" }, disabled: false });
  assert.equal(page.el("#sheet").open, true);
  assert.match(page.el("#sheet-body").innerHTML, /Why are you pausing\?/);
  assert.deepEqual(calls, [], "nothing goes out before the reason");
  await page.click({ dataset: { sheet: "ok" } });
  assert.deepEqual(calls, [], "an empty reason is not sent");
  page.el("#pz-why").value = "Upgrading\n the box   tonight.";
  await page.click({ dataset: { sheet: "ok" } });
  assert.deepEqual(calls.map(c => c[0]), ["auth/challenge", "api/actions/pause"]);
  assert.deepEqual(JSON.parse(calls[1][1]), { reason: "Upgrading the box tonight." });
  page.el("#pz-why").value = "x".repeat(201);
  await page.click({ dataset: { action: "pause" }, disabled: false });
  await page.click({ dataset: { sheet: "ok" } });
  assert.equal(calls.length, 2, "a reason over 200 bytes is not sent");
  page.el("#sheet").close();
  await page.click({ dataset: { action: "resume" }, disabled: false });
  assert.deepEqual(calls.slice(2).map(c => c[0]), ["auth/challenge", "api/actions/resume"]);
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

/* Serves the checked-in fixtures, so a screen has its real data. */
const fromFixtures = async url => {
  try {
    const text = fs.readFileSync(path.join(__dirname, url), "utf8");
    return { ok: true, status: 200, text: async () => text, json: async () => JSON.parse(text) };
  } catch { return down(); }
};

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

/* A fetch over fixtures/*.json for the real api/ paths; `over` maps a path to a reply (or a function), else the fixture. */
const fixtureFetch = over => async url => {
  const name = url.replace(/^api\//, "");
  if (name in over) return over[name]();
  const file = path.join(__dirname, "fixtures", name.startsWith("topics?") ? "topics.json" : `${name}.json`);
  const body = name.startsWith("topics?") ? JSON.stringify({ topics: [], next_before: null }) : fs.readFileSync(file, "utf8");
  return { ok: true, status: 200, text: async () => body };
};

test("a topic that closes after Show older does not drop another closed topic", async () => {
  let closed = closedTopics(25, { ticket: null });
  const reply = url => {
    const q = new URLSearchParams(url.split("?")[1]);
    const before = q.get("before");
    const all = closed.slice().sort((a, b) => b.closed_post - a.closed_post).filter(t => !before || t.closed_post < Number(before));
    const pg = all.slice(0, 20);
    return { ok: true, status: 200, text: async () => JSON.stringify({ topics: pg, next_before: all.length > 20 ? pg[19].closed_post : null }) };
  };
  const page = boot({ fixtures: false, hash: "#needs/t/t-49", fetch: async url => /^api\/topics\?state=closed/.test(url) ? reply(url) : fixtureFetch({})(url) });
  await tick(); await tick();
  const first = page.run('data["topics?state=closed&ticket=t-49"]');
  await page.click({ dataset: { older: String(first.next_before) } });
  assert.equal(page.run("older.length"), 5);
  closed = [...closed, ...closedTopics(1, { id: 5000, title: "newest", closed_post: 9500 })];
  await page.run("refresh()");
  const shown = new Set(page.run('data["topics?state=closed&ticket=t-49"].topics.concat(older).map(t => t.id)'));
  assert.equal(shown.size, 26);
  assert.equal(page.run('data["topics?state=closed&ticket=t-49"].topics.concat(older)').length, 26);
});

test("a fetch that never completes becomes an error in the footer", async () => {
  const never = (url, opt) => new Promise((_, rej) => opt.signal.addEventListener("abort", () => rej(opt.signal.reason)));
  const page = boot({ fixtures: false, fetch: never });
  await tick();
  assert.ok(page.timeouts.length > 0 && page.timeouts.every(t => t.ms === 8000));
  page.timeouts.forEach(t => t.abort());
  await tick(); await tick();
  assert.equal(page.run('errors["nav"]'), "timed out");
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
const shownClosed = page => page.run('data["topics?state=closed&ticket=t-49"].topics.concat(older).map(t => t.id)');

test("a failed fetch while rebuilding the older pages shows in the footer and is retried", async () => {
  const { st, fetch } = archive();
  const page = boot({ fixtures: false, hash: "#needs/t/t-49", fetch });
  await tick(); await tick();
  await page.click({ dataset: { older: String(page.run('data["topics?state=closed&ticket=t-49"].next_before')) } });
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
  const page = boot({ fixtures: false, hash: "#needs/t/t-49", fetch });
  await tick(); await tick();
  st.closed = closedTopics(125, { ticket: null }).map((t, i) => ({ ...t, closed_post: 9000 - i }));   // closed_post must be unique
  await page.run("refresh()");
  const show = () => page.click({ dataset: { older: String(page.run("older.next === undefined ? data['topics?state=closed&ticket=t-49'].next_before : older.next")) } });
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

test("Show older keeps focus although its cursor changes", async () => {
  const closed = closedTopics(25, { ticket: "t-49" });
  const page = boot({ fixtures: true, fetch: async url => /topics\.json/.test(url) ? { ok: true, status: 200, text: async () => JSON.stringify({ topics: closed }) } : fromFixtures(url), hash: "#needs/t/t-49" });
  await settle();
  strict(page, "#thread");
  assert.match(page.el("#thread").innerHTML, /data-older="/);
  page.document.activeElement = { dataset: { older: "stale-cursor" } };
  page.run("renderOpen(false)");
  assert.equal(page.el("[data-older]").focused, 1);
});

test("a failed poll that fails the same way again does not redraw", async () => {
  const page = boot({ fixtures: false, fetch: down });
  await tick();
  assert.equal(await page.run('load("nav")'), false);   // the boot refresh already saw HTTP 404
  assert.equal(page.run("errors['nav']"), "HTTP 404");
  page.run("delete errors['nav']");
  assert.equal(await page.run('load("nav")'), true);    // a new message is news
});



/* ---------- the screen, on the thread fixtures ---------- */
/* fixtures mode: the page reads fixtures/ itself. */
async function at(hash, opts = {}) {
  const page = boot({ fixtures: true, fetch: fromFixtures, hash, wide: true, ...opts });
  await settle();
  return page;
}
/* A live yardd over the thread fixtures that records each POST as [path, body, signed]. */
const apiFixture = n => n === "nav" ? "nav.json" : /^topics\/\d+$/.test(n) ? `threads/${n.slice(7)}.json` : n.startsWith("topics?") ? "threads.json" : `${n.split("?")[0]}.json`;
function live(posts, reply = () => ({ ok: true, text: "done", topic: 99 })) {
  return async (url, opt) => {
    const u = String(url).replace("https://yard.example/", "");
    if (opt && opt.method === "POST") {
      if (/auth\/challenge$/.test(u)) { posts.push([u, JSON.parse(opt.body).path, false]); return { ok: true, status: 200, json: async () => ({ assertion: true, publicKey: { challenge: "c" } }) }; }
      const write = [u, JSON.parse(opt.body), !!opt.headers["X-Yard-Assertion"]];
      if (/\/seen$/.test(u)) (posts.seen || Object.defineProperty(posts, "seen", { value: [] }).seen).push(write);   // the page's read marks, kept apart from the writes the owner makes
      else posts.push(write);
      return { ok: true, status: 200, json: async () => reply(u) };
    }
    if (u === "marks.json") return { ok: true, status: 200, text: async () => fs.readFileSync(path.join(__dirname, "marks.json"), "utf8") };
    try { const text = fs.readFileSync(path.join(__dirname, "fixtures", apiFixture(u.replace(/^api\//, ""))), "utf8"); return { ok: true, status: 200, text: async () => text }; } catch { return down(); }
  };
}
async function liveAt(hash, posts, reply, opts = {}) {
  const page = boot({ fixtures: false, fetch: live(posts, reply), hash, wide: true, ...opts });
  await settle();
  return page;
}
const box = (page, id, value = "") => Object.assign(page.el("#reply-text"), { tagName: "TEXTAREA", id: "reply-text", value, dataset: { draft: String(id) } });
/* The box as the page drew it: holding its draft. */
const boxNow = (page, id) => box(page, id, page.run(`draft.get(${JSON.stringify(String(id))})`));
/* Typing, as a keyboard does: each character is an input event that carries it. */
const typeIn = (page, ta, s) => { for (const ch of s) { ta.value += ch; ta.selectionStart = ta.value.length; page.input(ta, ch); } return ta; };
/* A paste, a deletion or an edit by dictation: the text changes and the event carries no typed character. The caret ends
   where the edit ends, as a browser leaves it; by default at the end of the text. */
const editTo = (page, ta, text, caret = text.length) => { ta.value = text; ta.selectionStart = caret; page.input(ta, null); return ta; };
const panelOf = page => page.el(".ctop").innerHTML;
const rowsOf = page => [...panelOf(page).matchAll(/data-(?:tag|chan)="([^"]*)"/g)].map(m => m[1]);
const order = (html, ids) => ids.map(id => html.indexOf(`data-row="${id}"`));

test("the fixtures cover every case the screen draws", () => {
  const threads = fixture("threads.json").topics, one = id => fixture(`threads/${id}.json`);
  const posts = threads.flatMap(t => one(t.id).posts);
  assert.ok(threads.some(t => t.members.filter(m => !["owner", "yardd"].includes(m)).length >= 3), "a thread with three roles");
  assert.ok(posts.some(p => p.question && p.answered == null) && posts.some(p => p.question && p.answered != null), "a question answered and unanswered");
  assert.ok(posts.some(p => p.reply_to != null && p.kind === "reply"), "a quoted reply");
  assert.ok(posts.some(p => p.kind === "event"), "events");
  assert.ok(posts.some(p => p.tags.length) && posts.some(p => p.cc.length), "a tag and a copy");
  assert.ok(threads.some(t => one(t.id).summary && one(t.id).summary.pending) && threads.some(t => one(t.id).summary && one(t.id).summary.text && !one(t.id).summary.pending), "a summary pending and done");
  assert.ok(threads.some(t => one(t.id).reading.length), "a role reading");
  const nav = fixture("nav.json");
  assert.ok(nav.works.some(w => w.kind === "work" && w.open) && nav.works.some(w => w.kind === "stream"), "a piece of work and a stream");
  assert.ok(threads.filter(t => t.sightings_7d != null).length >= 2, "a stream with keyed threads");
  assert.ok(threads.some(t => !t.work && t.members.length > 2), "General");
  assert.ok(fixture("direct/coordinator.json").topics.length, "a Direct conversation");
  assert.ok(threads.some(t => !t.members.includes("owner") && one(t.id).posts.some(p => p.sender !== "yardd" && Buffer.byteLength(p.text) > 2000)),
    "a role's post past 2,000 bytes in a thread the owner is not in");
});

test("Needs you: rows that need the owner first, then yours, then Muted at the foot; a muted thread the owner owes is lifted back", async () => {
  const page = await at("#needs");
  const html = page.el("#list").innerHTML;
  const [owed60, owed1, owed10, rest90, rest70, rest30, muted75] = order(html, [60, 1, 10, 90, 70, 30, 75]);
  const yours = html.indexOf("Yours, nothing needed"), muted = html.indexOf("<h2>Muted</h2>");
  assert.ok(Math.max(owed60, owed1, owed10) < yours && yours < Math.min(rest90, rest70, rest30) && Math.max(rest90, rest70, rest30) < muted && muted < muted75, html);
  // A role's plain reply to the owner's note asks nothing: the thread is under "Yours" and unread.
  assert.match(html, /class="t[^"]* unread" data-open="topic" data-id="90"/);
  assert.doesNotMatch(html, /data-row="50"/, "a stream's thread stays out of the default list");
  assert.match(html, /class="trow is-muted" data-row="60"/);
  // Colour is never the only mark: each row that needs the owner says so in words.
  // Three threads, and two permission requests (topics 100 and 104, ticket 35).
  assert.equal((html.match(/class="needs-tag">Needs you\.</g) || []).length, 5);
  assert.match(page.el("#nav").innerHTML, /5<span class="sr"> need you<\/span>/);
  assert.equal(page.document.title, "(5) Yard");
});

/* The app is called Yard wherever a name is shown, and no screen calls it the console (console-cards.md, The name). */
test("the header, the tab and the home-screen name read Yard, and no screen calls the app the console", async () => {
  for (const hash of ["#needs", "#needs/topic/10", "#system", "#w/flaky-tests"]) {
    const page = await at(hash);
    assert.match(page.el("#nav").innerHTML, /^<h1>Yard<\/h1>/);
    assert.match(page.document.title, /^(\(\d+\) )?Yard$/);
    // The thread column holds the roles' own posts, which may speak of the console; the scan of the scripts below covers its frame.
    for (const sel of ["#nav", "#list"]) assert.doesNotMatch(page.el(sel).innerHTML, /console/i, `${hash} ${sel}`);
  }
  for (const file of ["index.html", "enrol.html"]) {
    const html = fs.readFileSync(path.join(__dirname, file), "utf8");
    assert.match(html, /<meta name="apple-mobile-web-app-title" content="Yard">/, file);
    assert.match(html, /<title>Yard(: [^<]+)?<\/title>/, file);
    assert.doesNotMatch(html.replace(/<!--[\s\S]*?-->/g, ""), /console/i, file);
  }
  // Text the scripts put on screen: every string literal, double, single or backtick quoted, read in one pass with the
  // comments so a quote in a comment or a "//" in a string does not throw it off.
  const literals = src => (src.match(/\/\*[\s\S]*?\*\/|\/\/[^\n]*|"(?:[^"\\\n]|\\.)*"|'(?:[^'\\\n]|\\.)*'|`(?:[^`\\]|\\.)*`/g) || []).filter(t => !t.startsWith("/"));
  assert.deepEqual(literals(`// it's "x"\nf('open the console', "a//b", \`c\`) /* 'd' */`), ["'open the console'", '"a//b"', "`c`"]);
  for (const file of ["app.js", "enrol.js", "origin.js"]) {
    const strings = literals(fs.readFileSync(path.join(__dirname, file), "utf8"));
    assert.ok(strings.length > 10 || file !== "app.js", file);
    for (const lit of strings) assert.doesNotMatch(lit, /\bconsole\b/i, `${file}: ${lit}`);
  }
});

/* The enrol page shows yardd's error as it is, so the name in that error is what the owner reads. */
test("the enrol page shows yardd's refusal as sent, which names the app Yard", async () => {
  const enrolSrc = fs.readFileSync(path.join(__dirname, "enrol.js"), "utf8");
  const els = {}, el = sel => els[sel] || (els[sel] = { textContent: "", value: "abc", disabled: false, reset() {}, addEventListener(n, f) { this[n] = f; } });
  const error = "Yard has no passkey set up: [console] rp_id and origin are not set";
  const ctx = vm.createContext({
    document: { querySelector: el }, JSON, Promise, Error,
    window: { PublicKeyCredential: {} }, PublicKeyCredential: { parseCreationOptionsFromJSON: () => ({}) },
    fetch: async () => ({ ok: false, status: 404, json: async () => ({ ok: false, error }) })
  });
  vm.runInContext(enrolSrc, ctx);
  await el("#enrol").submit({ preventDefault() {} });
  assert.equal(el("#status").textContent, `Not registered: ${error}`);
  assert.doesNotMatch(el("#status").textContent.replace("[console]", ""), /console/i);
});

test("a row is unread when yardd says so; opening a thread clears its own", async () => {
  const page = await at("#needs");
  page.run(`data[listSource()].topics.find(t => t.id === 70).unread = true; render()`);
  const html = page.el("#list").innerHTML;
  assert.match(html, /class="t unread" data-open="topic" data-id="70"/);
  assert.doesNotMatch(html, /unread" data-open="topic" data-id="60"/);
  page.go("needs/topic/70"); await settle();
  page.run("render()");
  assert.doesNotMatch(page.el("#list").innerHTML, /unread" data-open="topic" data-id="70"/);
});

test("a stream lists its keyed threads with how often each was seen", async () => {
  const page = await at("#w/flaky-tests");
  const html = page.el("#thread").innerHTML;
  assert.match(html, /3 open, kept by switchyard/);
  assert.match(html, /Seen 2 times in 7 days/);
  assert.match(html, /Seen once in 7 days/);
});

test("a thread draws each kind of post: whole text, events, a quote, tags and copies, a question card", async () => {
  const page = await at("#w/fiber-cutover/topic/30");
  const html = page.el("#thread").innerHTML;
  assert.match(html, /<p class="event" id="post-31">Surveyor put this in Fiber cutover and added flywheel\.<\/p>/);
  assert.match(html, /<p class="event" id="post-33">Flywheel recorded your answer: &quot;Install it on the box\.\nThen restart[^<]*within the hour, stop it\.&quot;<\/p>/, "an event shows its whole text, not its cut headline");
  assert.match(html, /id="post-32"[^]*?<div class="text md"><p>Most of a merge is waiting on tests/, "a role's post in the owner's thread is drawn whole");
  assert.doesNotMatch(html, /Show the detail/);
  assert.match(html, /id="post-38"[^]*?<button type="button" class="quote" data-goquote="32"[^>]*>Flywheel: The box can take the queue/, "the owner's quote");
  assert.match(html, /id="post-37"[^]*?<button type="button" class="quote" data-goquote="32"[^>]*>Flywheel: The box can take the queue/, "a role's quote");
  assert.match(html, /tagged flywheel and coordinator, copied design/);
  assert.match(html, /<b>Flywheel<\/b> <time>[^<]*<\/time>[^]*?<section class="question done folded"/);
  await page.click({ dataset: { unfold: "34" } });
  const open = page.el("#posts").innerHTML;
  assert.match(open, /<div class="qlabel">Switchyard answered [^]*?data-unfold="34" aria-expanded="true">Hide<\/button>/);
  assert.match(open, /class="opt chosen"><p class="oh"><span class="k">A<\/span>[\s\S]*?Switchyard's answer/);
  assert.match(html, /Flywheel is reading now\./);
  assert.match(html, /<a href="#w\/fiber-cutover\/topic\/50" data-post="50">#50<\/a>/);
});

test("an open and an archived thread's actions sheet offers Summarise", async () => {
  for (const id of ["10", "80"]) {
    const page = await at(`#needs/topic/${id}`);
    await page.click({ dataset: { more: id } });
    assert.match(page.el("#sheet-body").innerHTML, new RegExp(`data-sum="${id}">Summarise</button>`), id);
  }
});

/* A post's text without its files, which the page draws itself (ticket 44): what a post's text may not draw. */
const noFiles = h => h.replace(/<div class="files">(?:<div class="imgs">[\s\S]*?<\/div>)?[\s\S]*?<\/div>/g, "");
test("a post body holding <img> and <script> renders as those characters and causes no request", async () => {
  const urls = [];
  const page = boot({ fixtures: true, fetch: async url => { urls.push(String(url)); return fromFixtures(url); }, hash: "#needs/topic/10", wide: true });
  await settle();
  const html = noFiles(page.el("#thread").innerHTML);
  assert.match(html, /&lt;img src=&quot;<a href="https:\/\/example\.invalid\/x\.png" [^>]*>https:\/\/example\.invalid\/x\.png<\/a>&quot;&gt;/);
  assert.match(html, /&lt;script&gt;alert\(1\)&lt;\/script&gt;/);
  assert.doesNotMatch(html, /<img|<script/i);
  assert.ok(urls.every(u => !/example\.invalid/.test(u)), urls.join(" "));
  // A URL becomes a link that opens in a new tab with no referrer.
  assert.match(html, /<a href="https:\/\/example\.com\/notes" target="_blank" rel="noopener noreferrer">/);
});

test("fonts are served locally and the page names no other origin", () => {
  const css = fs.readFileSync(path.join(__dirname, "app.css"), "utf8"), html = fs.readFileSync(path.join(__dirname, "index.html"), "utf8");
  const urls = [...css.matchAll(/url\(["']?([^"')]+)/g)].map(m => m[1]);
  assert.ok(urls.length >= 2);
  for (const u of urls) { assert.match(u, /^fonts\/[\w-]+\.woff2$/); assert.ok(fs.existsSync(path.join(__dirname, u)), u); }
  assert.doesNotMatch(html, /(src|href)=["']?(https?:)?\/\//);
  assert.doesNotMatch(css, /@import|https?:/);
  assert.doesNotMatch(src.replace(/https:\\\/\\\/\[\^\\s<\]\+/g, ""), /fetch\(["'`]https?:|src=["'`]https?:/);
});

test("every weight the CSS names has a face of its own", () => {
  const css = fs.readFileSync(path.join(__dirname, "app.css"), "utf8");
  const faces = [...css.matchAll(/@font-face \{[^}]*font-weight: (\d+);[^}]*font-display: swap;[^}]*url\("(fonts\/[\w-]+\.woff2)"\)/g)];
  assert.deepEqual(faces.map(m => m[1]).sort(), ["400", "500", "600", "700"]);
  for (const m of faces) assert.ok(fs.existsSync(path.join(__dirname, m[2])), m[2]);
  // Each weight points at the file of that weight, and no two weights share a file's bytes.
  const named = { 400: "Regular", 500: "Medium", 600: "SemiBold", 700: "Bold" };
  for (const m of faces) assert.equal(m[2], `fonts/AtkinsonHyperlegibleNext-${named[m[1]]}.woff2`, `weight ${m[1]}`);
  const bytes = faces.map(m => fs.readFileSync(path.join(__dirname, m[2])).toString("base64"));
  assert.equal(new Set(bytes).size, 4, "two weights draw from the same file");
  const used = new Set([...css.matchAll(/font-weight:\s*([^;}\s]+)/g)].map(m => m[1]));
  assert.deepEqual([...used].filter(w => !["400", "500", "600", "700"].includes(w)), [], "a weight with no face is drawn from another one");
});

test("every request the page makes goes to its own origin", async () => {
  const urls = [];
  const page = boot({ fixtures: false, fetch: async (url, opt) => { urls.push(String(url)); return live([])(url, opt); }, hash: "#needs/topic/10", wide: true });
  await settle();
  page.go("w/flaky-tests/topic/50"); await settle();
  page.go("dm/coordinator"); await settle();
  assert.ok(urls.length > 3);
  assert.ok(urls.every(u => !/^[a-z]+:/.test(u) || u.startsWith("https://yard.example/")), urls.join(" "));
});

/* ---------- Markdown in the page (console-cards.md) ---------- */
const postOf = (html, id) => { const at = html.indexOf(`id="post-${id}"`); return html.slice(at, html.indexOf('id="post-', at + 10)); };

test("a post's text draws Markdown: a table, a nested list, a fenced block and a link", async () => {
  const page = await at("#needs/topic/10");
  const p = postOf(page.el("#thread").innerHTML, 14);
  assert.match(p, /<div class="text md"><p>Written up as a design change\./);
  assert.match(p, /<div class="text md">[\s\S]*<table>\s*<thead>\s*<tr>\s*<th>Role<\/th>/);
  assert.match(p, /<ul>\s*<li>Changed\s*<ul>\s*<li>identities\.md, section 4<\/li>/);
  assert.match(p, /<pre><code>yard decision record --owner-said D-118-2 --text &quot;Keep the touch off/);
  assert.match(p, /<a href="https:\/\/example\.com\/pull\/118" target="_blank" rel="noopener noreferrer">https:\/\/example\.com\/pull\/118<\/a>/);
});

test("raw HTML, an image, a javascript: link and a data: link draw no element of their own and load nothing", async () => {
  const urls = [];
  const page = boot({ fixtures: true, fetch: async url => { urls.push(String(url)); return fromFixtures(url); }, hash: "#needs/topic/10", wide: true });
  await settle();
  const p = noFiles(postOf(page.el("#thread").innerHTML, 12));
  assert.doesNotMatch(p, /<img|<script|<iframe|<object|<embed|<source|<video|<audio/i);
  assert.doesNotMatch(p, /href="(javascript|data):/i);
  assert.match(p, /&lt;img src=&quot;/);
  assert.match(p, /!<a href="https:\/\/example\.invalid\/d\.png" target="_blank" rel="noopener noreferrer">a diagram<\/a>/, "an image is drawn as its link");
  assert.match(p, /\[run it\]\(javascript:alert\(1\)\)/, "a javascript: link stays text");
  assert.match(p, /\[open it\]\(data:text\/html,hi\)/, "a data: link stays text");
  assert.equal((p.match(/<a /g) || []).length, 2, "only the two https links are links");
  assert.ok(urls.every(u => !/example\.invalid|^[a-z]+:/i.test(u)), urls.join(" "));
});

test("Markdown keeps a single newline as a break and links a bare URL and #<id>, but not #<id> in code", async () => {
  const page = boot({ fixtures: true, fetch: down });
  await tick();
  const md = (text, ids) => page.run(`mdHtml(${JSON.stringify(text)}, new Set(${JSON.stringify(ids || [])}))`);
  assert.match(md("one\ntwo"), /<p>one<br>\s*two<\/p>/);
  assert.match(md("see http://example.com/a and https://example.com/b."), /<a href="http:\/\/example\.com\/a" target="_blank" rel="noopener noreferrer">[\s\S]*<a href="https:\/\/example\.com\/b" target="_blank" rel="noopener noreferrer">https:\/\/example\.com\/b<\/a>\./);
  assert.match(md("Same as #50.", [50]), /Same as <a href="#post-50" data-post="50">#50<\/a>\./);
  page.run(`state.view = "w/eval"`);
  assert.match(md("#51 first\n(#52) then"), /<a href="#w\/eval\/topic\/51" data-post="51">#51<\/a> first<br>\s*\(<a href="#w\/eval\/topic\/52" data-post="52">#52<\/a>\)/);
  const code = md("`#50` and\n\n```\n#51\n```", [50, 51]);
  assert.doesNotMatch(code, /data-post/);
  assert.match(code, /<code>#50<\/code>/);
  assert.doesNotMatch(md("a#50 and [x #50](https://example.com/)", [50]), /data-post/, "not inside a word or a link");
  assert.match(md("~~gone~~ **bold**\n\n> quoted\n\n# Head\n\n---"), /<s>gone<\/s> <strong>bold<\/strong>[\s\S]*<blockquote>[\s\S]*<h1>Head<\/h1>\s*<hr>/);
  assert.doesNotMatch(md("<mailto:a@example.com> www.example.com a@example.com [x](/relative)"), /<a /, "only http and https and # routes are links");
});

test("a #<id> inside emphasis links, judged by the visible text before it", async () => {
  const page = boot({ fixtures: true, fetch: down });
  await tick();
  const md = text => page.run(`mdHtml(${JSON.stringify(text)}, new Set([50]))`);
  const ref = `<a href="#post-50" data-post="50">#50</a>`;
  assert.match(md("**#50**"), new RegExp(`<strong>${ref}</strong>`));
  assert.match(md("*#50* and ~~#50~~"), new RegExp(`<em>${ref}</em> and <s>${ref}</s>`));
  assert.match(md("See **#50** and (*#50*)"), new RegExp(`See <strong>${ref}</strong> and \\(<em>${ref}</em>\\)`));
  assert.match(md("one\n**#50**"), new RegExp(`one<br>\\s*<strong>${ref}</strong>`));
  assert.doesNotMatch(md("**a**#50 and `x`#50 and **a#50**"), /data-post/, "text before it, in or out of emphasis, makes it part of a word");
  assert.doesNotMatch(md("**`#50`**"), /data-post/, "not in code");
});

test("a report's full body in the role sheet draws Markdown, and a done-when item does too", async () => {
  const page = boot({ fixtures: true, fetch: down });
  await tick();
  const role = { ...fixture("roles/flywheel.json") };
  role.posts = [{ at: 1, decision: null, id: 3, kind: "report", lines: ["Merged **t-56**", "", "```", "yard card check", "```", "", "[the PR](https://example.com/pull/56)"], sender: "flywheel", ticket: "t-56" }];
  const rv = page.run(`roleView(${JSON.stringify(role)}, { topics: [] })`);
  assert.match(rv, /<div class="md"><p>Merged <strong>t-56<\/strong><\/p>\s*<pre><code>yard card check\n<\/code><\/pre>/);
  assert.match(rv, /<a href="https:\/\/example\.com\/pull\/56" target="_blank" rel="noopener noreferrer">the PR<\/a>/);
  assert.doesNotMatch(rv, /<li>Merged/, "not one list item per line");
  page.run(`state.open = { kind: "t", id: "t-44" }`);
  const t = { ...fixture("tickets/t-44.json"), done_when: ["Run `yard card check` and **pass**", "See [docs](https://example.com/d)"] };
  const tv = page.run(`ticketView(${JSON.stringify(t)}, [{ topics: [] }, { topics: [], next_before: null }])`);
  assert.match(tv, /<li><div class="md"><p>Run <code>yard card check<\/code> and <strong>pass<\/strong><\/p>\s*<\/div><\/li>/);
  assert.match(tv, /<li><div class="md"><p>See <a href="https:\/\/example\.com\/d" target="_blank" rel="noopener noreferrer">docs<\/a><\/p>/);
});

test("an older question draws its for, then against lines as plain paragraphs with no label; a headline and an option label stay text", async () => {
  const page = boot({ fixtures: true, fetch: down });
  await tick();
  const p = { id: 7, at: 1, sender: "design", kind: "question", to: "owner", text: "**Ship** it?", headline: "**Ship** it?", tags: [], cc: [], reply_to: null, answered: null,
    question: { context: ["See `yard read`"], recommendation: "A: **now**", options: [{ key: "A", label: "**x**", recommended: true, for: ["It is *fast*"], against: ["- one\n- two"] }] } };
  const html = page.run(`questionHtml(${JSON.stringify(p)}, { id: null }, { posts: [], ids: new Set() })`);
  assert.match(html, /<p class="head">\*\*Ship\*\* it\?<\/p>/);
  assert.match(html, /<b>\*\*x\*\*<\/b>/, "an option label shows its asterisks");
  assert.match(html, /<li><div class="md"><p>See <code>yard read<\/code><\/p>/);
  assert.match(html, /<div class="ob"><div class="rec md"><p><b>Design recommends this\.<\/b> A: <strong>now<\/strong><\/p>\n<\/div><div class="md"><p>It is <em>fast<\/em><\/p>\n<\/div><div class="md"><ul>\s*<li>one<\/li>/, "the recommendation, then for, then against");
  assert.doesNotMatch(html, /For:|Against:|class="recw/);
});

/* ---------- Console 58: the question card in prose, folded when answered ---------- */
const qpost = (question, extra = {}) => ({ id: 7, at: 1, sender: "design", kind: "question", to: "owner", text: "Ship it?", headline: "Ship it?", tags: [], cc: [], reply_to: null, answered: null, question: { context: [], diffs: undefined, ...question }, ...extra });
const card = (page, p, posts = []) => page.run(`questionHtml(${JSON.stringify(p)}, { id: null }, { posts: ${JSON.stringify(posts)}, ids: new Set() })`);

test("an option in prose draws its key, its label as a heading and its body paragraphs inset; the recommendation sits on the recommended option", async () => {
  const page = boot({ fixtures: true, fetch: down });
  await tick();
  const html = card(page, qpost({ recommendation: "B. Waiting costs a *day*.", options: [
    { key: "A", label: "Now", recommended: false, body: ["One.", "Two."] },
    { key: "B", label: "Later", recommended: true, body: ["Three."], for: ["Not drawn."], against: ["Not drawn."] }] }));
  assert.match(html, /<div class="opt"><p class="oh"><span class="k">A<\/span><b>Now<\/b><\/p>\s*<div class="ob"><div class="md"><p>One\.<\/p>\n<\/div><div class="md"><p>Two\.<\/p>\n<\/div><\/div><\/div>/);
  assert.match(html, /<span class="k">B<\/span><b>Later<\/b><\/p>\s*<div class="ob"><div class="rec md"><p><b>Design recommends this\.<\/b> Waiting costs a <em>day<\/em>\.<\/p>\n<\/div><div class="md"><p>Three\.<\/p>/, "on B, between its heading and its body, without the B. prefix");
  assert.doesNotMatch(html, /Not drawn|For|Against|class="recw/, "body only; no labels; no separate block");
  assert.equal((html.match(/recommends this/g) || []).length, 1);
});

test("a recommendation starting with the key and a full stop is drawn without it; one naming no flagged option is a block after the options", async () => {
  const page = boot({ fixtures: true, fetch: down });
  await tick();
  const one = card(page, qpost({ recommendation: "A. Because.", options: [{ key: "A", label: "Yes", recommended: true, body: ["P."] }] }));
  assert.match(one, /recommends this\.<\/b> Because\.<\/p>/);
  const colon = card(page, qpost({ recommendation: "A: Because.", options: [{ key: "A", label: "Yes", recommended: true, body: ["P."] }] }));
  assert.match(colon, /recommends this\.<\/b> A: Because\.<\/p>/, "only a key and a full stop is left off");
  const none = card(page, qpost({ recommendation: "Either works.", options: [{ key: "A", label: "Yes", recommended: false, body: ["P."] }, { key: "B", label: "No", recommended: false, body: ["Q."] }] }));
  assert.match(none, /<span class="k">B<\/span>[^]*<\/div><\/div>\s*<div class="recw md"><p>Either works\.<\/p>/, "after the options, never dropped");
  assert.doesNotMatch(none, /recommends this/);
});

test("a marked answer post marks its folded question card, and a redraw keeps it", async () => {
  const page = await at("#w/fiber-cutover/topic/30");
  page.run(`state.marked = { id: 35, until: Date.now() + 2000 }; renderOpen(false)`);
  assert.match(postOf(page.el("#posts").innerHTML, 34), /<section class="question done folded marked"[^>]*data-answer="35"/);
  page.run(`state.marked = null; renderOpen(false)`);
  assert.doesNotMatch(postOf(page.el("#posts").innerHTML, 34), /folded marked/);
});

test("an answered card folds to a tick, the question, the chosen option's chip and Show; its answer post is not drawn and its note shows under the row", async () => {
  const page = await at("#w/fiber-cutover/topic/30");
  const html = page.el("#thread").innerHTML, q = postOf(html, 34);
  assert.match(q, /<section class="question done folded" aria-label="Question for switchyard, answered" data-answer="35"><div class="qrow"><span class="qtick" role="img" aria-label="Answered">[^]*?<\/span><p class="head">Move the queue now, or after the third box worker\?<\/p><span class="qchip">A\. Move now with 2 workers<\/span><button type="button" class="qshow" data-unfold="34" aria-expanded="false">Show<\/button><\/div><div class="qnote md"><p>The box's disk is fast enough that 2 workers keep up with a normal day\.<\/p>/);
  assert.doesNotMatch(q, /class="opt|class="ctx|data-pick/, "one row");
  assert.doesNotMatch(html, /id="post-35"/, "the answer's own post is not drawn");
  // Show unfolds the whole card and becomes Hide; Hide folds it again.
  await page.click({ dataset: { unfold: "34" } });
  const open = postOf(page.el("#posts").innerHTML, 34);
  assert.match(open, /<section class="question done" [^]*data-unfold="34" aria-expanded="true">Hide<\/button>[^]*class="opt chosen"[^]*<p class="answered">[^]*<div class="qnote md">/);
  assert.doesNotMatch(page.el("#posts").innerHTML, /id="post-35"/, "still not drawn while unfolded");
  await page.click({ dataset: { unfold: "34" } });
  assert.match(postOf(page.el("#posts").innerHTML, 34), /question done folded/);
  // Nothing is kept: leaving the thread folds it again.
  await page.click({ dataset: { unfold: "34" } });
  page.run(`resetComposer({ kind: "topic", id: 10 })`);
  assert.equal(page.run(`state.unfolded.size`), 0);
});

test("an answer that matches no option draws no chip, and its post stays in the thread; an answer \"<key>, words\" shows the words as the note", async () => {
  const page = boot({ fixtures: true, fetch: down });
  await tick();
  const opts = { recommendation: "", options: [{ key: "A", label: "Yes", recommended: true, body: ["P."] }, { key: "B", label: "No", recommended: false, body: ["Q."] }] };
  const ans = text => ({ id: 8, at: 2, sender: "owner", kind: "answer", text, headline: null, tags: [], cc: [], reply_to: 7, answered: null, question: null, to: null });
  const words = card(page, qpost(opts, { answered: 8 }), [ans("Neither: wait a week.")]);
  assert.match(words, /question done folded/);
  assert.doesNotMatch(words, /qchip|qnote/);
  const ctx = posts => `{ posts: ${JSON.stringify(posts)}, ids: new Set() }`;
  assert.deepEqual(page.run(`JSON.stringify([...foldedAnswers(${ctx([qpost(opts, { answered: 8 }), ans("Neither: wait a week.")])})])`), "[]", "drawn in the thread");
  const comma = card(page, qpost(opts, { answered: 8 }), [ans("B, and tell flywheel.")]);
  assert.match(comma, /<span class="qchip">B\. No<\/span>[^]*<div class="qnote md"><p>and tell flywheel\.<\/p>/);
  assert.deepEqual(page.run(`JSON.stringify([...foldedAnswers(${ctx([qpost(opts, { answered: 8 }), ans("B, and tell flywheel.")])})])`), "[8]");
  const bare = card(page, qpost(opts, { answered: 8 }), [ans("A. Yes")]);
  assert.match(bare, /<span class="qchip">A\. Yes<\/span>/);
  assert.doesNotMatch(bare, /qnote/, "the label alone is no note");
});

test("a question's diffs draw under The whole change, cut at shown lines with the rest opening in place", async () => {
  const page = boot({ fixtures: true, fetch: down });
  await tick();
  const text = ["@@ -0,0 +1,3 @@", "+on: push", "+permissions:", "+  contents: <read>"].join("\n") + "\n";
  const p = { id: 8, at: 1, sender: "yardd", kind: "question", to: "owner", text: "T", headline: "T", tags: [], cc: [], reply_to: null, answered: null,
    question: { context: [], recommendation: "R", options: [], diffs: [{ path: ".github/workflows/app.yml", text, shown: 2 }] } };
  const html = page.run(`questionHtml(${JSON.stringify(p)}, { id: null }, { posts: [], ids: new Set() })`);
  assert.match(html, /<p><b>The whole change<\/b><\/p><p><code>\.github\/workflows\/app\.yml<\/code><\/p><pre><code>@@ -0,0 \+1,3 @@\n\+on: push<\/code><\/pre>/);
  assert.match(html, /<div class="fold"><button type="button" class="foldbtn" data-fold="q8\.d0" data-fold-to="open" aria-expanded="false" aria-controls="fold-q8_d0">2 more lines<\/button><div class="foldrest" id="fold-q8_d0" hidden><pre><code>\+permissions:\n\+  contents: &lt;read&gt;<\/code><\/pre><button type="button" class="foldbtn" data-fold="q8\.d0" data-fold-to="close" aria-expanded="true" aria-controls="fold-q8_d0">Show less<\/button><\/div><\/div>/,
    "closed, \"2 more lines\" follows the shown lines; the rest ends with \"Show less\" at its foot (D-362-1)");
  assert.doesNotMatch(html, /<details/);
  const none = { ...p, question: { ...p.question, diffs: undefined } };
  assert.doesNotMatch(page.run(`questionHtml(${JSON.stringify(none)}, { id: null }, { posts: [], ids: new Set() })`), /The whole change/);
});

test("on a question with a whole change, the answer buttons follow the change", async () => {
  const page = boot({ fixtures: true, fetch: down });
  await tick();
  const opt = k => ({ key: k, label: "L" + k, for: [], against: [], recommended: false });
  const p = { id: 9, at: 1, sender: "yardd", kind: "question", to: "owner", text: "T", headline: "T", tags: [], cc: [], reply_to: null, answered: null,
    question: { context: [], recommendation: "R", options: [opt("A"), opt("B")], diffs: [{ path: "w.yml", text: "+a\n", shown: 1 }] } };
  const t = { state: "open", owes: ["owner"], posts: [p] };
  const html = page.run(`questionHtml(${JSON.stringify(p)}, ${JSON.stringify(t)}, { thread: ${JSON.stringify(t)}, posts: [], ids: new Set() })`);
  assert.match(html, /The whole change[\s\S]*<div class="picks"[\s\S]*<\/section>$/, "the change, then the buttons, closing the card");
});

/* ---------- t-255: a question with a card is answered by the card, never by an option button ---------- */
test("an open card question draws no option buttons and shows the card's text form; the same question without a card keeps its buttons", async () => {
  const page = boot({ fixtures: true, fetch: down });
  await tick();
  const text = "Day: 2026-12-10\n[Schedule it] [Not this week]";
  const p = qpost({ options: [{ key: "A", label: "Thursday", recommended: false, body: ["Quiet."] }] },
    { card: { v: 1 }, card_text: text, card_answer: null, card_rule: false, sender: "surveyor" });
  const draw = post => { const t = { state: "open", owes: ["owner"], posts: [post] }; return page.run(`questionHtml(${JSON.stringify(post)}, ${JSON.stringify(t)}, { thread: ${JSON.stringify(t)}, posts: [], ids: new Set() })`); };
  const withCard = draw(p);
  assert.doesNotMatch(withCard, /data-pick|class="picks"/, "no option button beside a card");
  assert.match(withCard, /class="opt"/, "the option stays as text");
  assert.match(withCard, /class="cardtext md"[^]*Day: 2026-12-10[^]*\[Schedule it\] \[Not this week\]/, "the text form is shown");
  assert.match(draw({ ...p, card: null, card_text: null }), /data-pick="A"/, "no card: the buttons stay");
});

/* ---------- t-484: a role's question to merge past a failing check ---------- */
test("a question to the owner while its ticket is parked on a failing check carries the console's line with the pull request; no other does", async () => {
  const page = boot({ fixtures: true, fetch: down });
  await tick();
  const p = qpost({ options: [] }, { sender: "flywheel", text: "Merge t-5 past the failing lint?", headline: "Merge t-5 past the failing lint?" });
  const draw = (post, t) => page.run(`questionHtml(${JSON.stringify(post)}, ${JSON.stringify(t)}, { thread: ${JSON.stringify(t)}, posts: [], ids: new Set() })`);
  const red = { state: "open", owes: ["owner"], posts: [p], ci_failed: { pr: 42, pr_url: "https://github.com/o/r/pull/42" } };
  const html = draw(p, red);
  assert.match(html, /<p class="head">Merge t-5 past the failing lint\?<\/p>[^]*<p class="mergepast">Yard will not merge it\. Merging past it is yours alone, on GitHub: <a href="https:\/\/github\.com\/o\/r\/pull\/42" target="_blank" rel="noopener noreferrer" data-ext="PR #42">pull request #42<\/a>\.<\/p>[^]*<\/section>$/);
  assert.doesNotMatch(html, /data-action="merge"|>Merge</, "no merge control: the owner answers in the thread");
  assert.doesNotMatch(draw(p, { ...red, ci_failed: null }), /mergepast/, "a ticket not parked on a failing check");
  assert.doesNotMatch(draw({ ...p, to: "builder" }, red), /mergepast/, "a question to a role");
  assert.match(draw(p, { ...red, ci_failed: { pr: null, pr_url: null } }), /<p class="mergepast">Yard will not merge it\. Merging past it is yours alone, on GitHub\.<\/p>/, "no pull request known: no link");
  assert.doesNotMatch(draw(p, { ...red, ci_failed: { pr: 1, pr_url: "javascript:alert(1)" } }), /javascript:/);
});

test("the owner's post, a ticket's body and every full decision text draw Markdown; a title and an event line do not", async () => {
  const page = boot({ fixtures: true, fetch: down });
  await tick();
  const ctx = `{ posts: [], ids: new Set() }`;
  const post = extra => JSON.stringify({ id: 9, at: 1, sender: "owner", kind: "reply", text: "**yes**\nnow", headline: null, tags: [], cc: [], reply_to: null, question: null, answered: null, to: null, ...extra });
  assert.match(page.run(`postHtml(${post()}, ${ctx})`), /<div class="text md"><p><strong>yes<\/strong><br>\s*now<\/p>/);
  assert.match(page.run(`postHtml(${post({ sender: "yardd", kind: "event" })}, ${ctx})`), /<p class="event" id="post-9">\*\*yes\*\*\nnow<\/p>/);
  assert.match(page.run(`postHtml(${post({ kind: "closed" })}, ${ctx})`), /“\*\*yes\*\*\nnow”/);
  page.run(`state.open = { kind: "t", id: "t-44" }`);
  const t = { ...fixture("tickets/t-44.json"), title: "**T**", problem: "A `b`", after: "- c", intro: null };
  t.decisions = [{ ...t.decisions[0], text: "Use *this*", replaced_by: null }];
  const tv = page.run(`ticketView(${JSON.stringify(t)}, [{ topics: [] }, { topics: [], next_before: null }])`);
  assert.match(tv, /<div class="qtitle">\*\*T\*\*<\/div>/);
  assert.match(tv, /Problem<\/h3><div class="md"><p>A <code>b<\/code><\/p>/);
  assert.match(tv, /After this<\/h3><div class="md"><ul>/);
  assert.match(tv, /<div class="dtext md"><p>Use <em>this<\/em><\/p>/);
  const intro = page.run(`ticketView(${JSON.stringify({ ...t, problem: null, after: null, intro: "**why**" })}, [{ topics: [] }, { topics: [], next_before: null }])`);
  assert.match(intro, /What it is for<\/h3><div class="md"><p><strong>why<\/strong><\/p>/);
  const role = { ...fixture("roles/flywheel.json") };
  role.repo_decisions = [{ ...role.repo_decisions[0], text: "Rule: `x`" }];
  role.posts = [{ at: 1, decision: { id: "D-1-1", ratified_at: null, ratified_by: null }, id: 3, kind: "decision", lines: ["D-1-1: hold **t-56**"], sender: "flywheel", ticket: "t-56" }];
  const rv = page.run(`roleView(${JSON.stringify(role)}, { topics: [] })`);
  assert.match(rv, /<div class="md"><p>Rule: <code>x<\/code><\/p>/);
  assert.match(rv, /<div class="md"><p>D-1-1: hold <strong>t-56<\/strong><\/p>/);
  const sys = { ...fixture("system.json") };
  sys.recorded_answers = [{ ...sys.recorded_answers[0], text: "Yes, *ship*" }];
  const sv = page.run(`systemHtml(${JSON.stringify(sys)})`);
  assert.match(sv, /<div class="said md"><p>Yes, <em>ship<\/em><\/p>/);
  assert.match(sv, /aria-label="Not what I said: Yes, \*ship\*"/);
});

test("the vendored parser makes no request of its own", () => {
  assert.doesNotMatch(markdownSrc, /\bfetch\(|XMLHttpRequest|sendBeacon|WebSocket|EventSource|importScripts|new Image\b/);
  const html = fs.readFileSync(path.join(__dirname, "index.html"), "utf8");
  assert.ok(html.indexOf('src="vendor/markdown-it.min.js"') < html.indexOf('src="app.js"'), "the parser loads before app.js");
});

test("a question card answers with one press and a confirm; the selected option pressed again deselects", async () => {
  const posts = [];
  const page = await liveAt("#needs/topic/1", posts);
  assert.match(page.el("#thread").innerHTML, /data-pick="A" data-q="1" aria-pressed="false"/);
  await page.click({ dataset: { pick: "A", q: "1" } });
  assert.match(page.el("#posts").innerHTML, /data-pick="A" data-q="1" aria-pressed="true"/);
  assert.equal(page.el("[data-send]").textContent, "Send answer");
  await page.click({ dataset: { pick: "A", q: "1" } });
  assert.equal(page.el("[data-send]").textContent, "Send");
  await page.click({ dataset: { pick: "B", q: "1" } });
  box(page, 1, "and do it tonight");
  await page.click({ dataset: { send: "1" }, disabled: false });
  assert.equal(page.el("#sheet").open, false, "no confirm sheet");
  assert.deepEqual(posts, [["api/questions/1/answer", { option: "B", text: "and do it tonight" }, false]]);
  // A keep-list question's answer fetches the one-use challenge on that press.
  page.run('data["topics/1"].keep_list = true');
  await page.click({ dataset: { pick: "A", q: "1" } });
  box(page, 1, "and do it tonight");
  await page.click({ dataset: { send: "1" }, disabled: false });
  assert.deepEqual(posts.slice(1), [["auth/challenge", "/api/questions/1/answer", false], ["api/questions/1/answer", { option: "A", text: "and do it tonight" }, true]]);
});

test("a question inside a thread is answered by its own id", async () => {
  const posts = [];
  const page = await liveAt("#needs/topic/10", posts);
  assert.match(page.el("#thread").innerHTML, /<b>Design<\/b> <time>[^<]*<\/time><\/div><\/div><section class="question owed"[^>]*>\s*<div class="qlabel">Asks you<\/div>/);
  await page.click({ dataset: { pick: "A", q: "18" } });
  box(page, 10, "");
  await page.click({ dataset: { send: "10" }, disabled: false });
  assert.deepEqual(posts, [["api/questions/18/answer", { option: "A" }, false]]);
});

test("Reply on a post quotes it, and the reply carries reply_to", async () => {
  const posts = [];
  const page = await liveAt("#needs/topic/10", posts);
  assert.match(page.el("#thread").innerHTML, /<button type="button" class="pb" data-replyto="12" aria-label="Reply" title="Reply"><svg/);
  await page.click({ dataset: { replyto: "12" } });
  assert.match(page.el(".ctop").innerHTML, /Replying to Design: The touch only stops an agent/);
  box(page, 10, "Why not both?");
  await page.click({ dataset: { send: "10" }, disabled: false });
  assert.deepEqual(posts, [["api/topics/10/reply", { text: "Why not both?", reply_to: 12, tags: [], cc: [] }, false]]);
  assert.ok(!("quiet" in posts[0][1]), "the owner's reply is never quiet");
  assert.doesNotMatch(src, /\bquiet\s*:/, "no write the page makes names quiet");
  assert.doesNotMatch(page.el(".ctop").innerHTML, /Replying to/, "the quote clears once sent");
});

test("typing @ opens the panel; a pick writes @name and is a tag; the line says who will start; Copy writes cc @name", async () => {
  const posts = [];
  const page = await liveAt("#w/fiber-cutover/topic/30", posts);
  const ta = boxNow(page, 30);
  typeIn(page, ta, "@");
  assert.match(panelOf(page), /<ul class="picker" aria-label="Roles">[\s\S]*data-tag="design"[\s\S]*data-cc="design" aria-label="Copy Design in">Copy</);
  await page.click({ dataset: { tag: "design" } });
  assert.equal(ta.value, "@design ");
  assert.equal(page.run("state.panel"), null, "a pick closes the panel");
  assert.doesNotMatch(panelOf(page), /class="picker"/);
  assert.match(page.el(".cfoot").innerHTML, /Sending starts a session for Design\./);
  typeIn(page, ta, "and @");
  await page.click({ dataset: { tag: "flywheel" } });
  typeIn(page, ta, "@");
  await page.click({ dataset: { cc: "switchyard" } });
  assert.equal(ta.value, "@design and @flywheel cc @switchyard ");
  const line = page.el(".cfoot").innerHTML;
  assert.match(line, /Flywheel is already reading, so nothing new starts\./);
  assert.match(line, /Switchyard is copied in and starts nothing\./);
  typeIn(page, ta, "have a look");
  await page.click({ dataset: { send: "30" }, disabled: false });
  assert.deepEqual(posts, [["api/topics/30/reply", { text: "@design and @flywheel cc @switchyard have a look", reply_to: null, tags: ["design", "flywheel"], cc: ["switchyard"] }, false]]);
  assert.equal(page.run(`store.get(PICKS("30"))`), null, "a sent draft's picks go with it");
});

test("a Direct box lists its own role only, under a line pointing to a channel; other letters show the line alone (Amendment 2026-12-09 (24))", async () => {
  const NOTE = '<li class="note">For another role, start a thread in a channel.</li>';
  for (const [hash, id] of [["#dm/coordinator", "dm.coordinator"], ["#dm/coordinator/topic/90", "90"], ["#needs/topic/90", "90"]]) {
    const posts = [];
    const page = await liveAt(hash, posts);
    const ta = boxNow(page, id);
    typeIn(page, ta, "@");
    assert.deepEqual(rowsOf(page), ["coordinator"], hash);
    assert.ok(panelOf(page).endsWith(`${NOTE}</ul>`), hash + ": the line is under the role");
    assert.deepEqual([...panelOf(page).matchAll(/data-cc="([^"]*)"/g)].map(m => m[1]), ["coordinator"], hash + ": no Copy for another role");
    typeIn(page, ta, "des");
    assert.deepEqual(rowsOf(page), [], hash);
    assert.match(panelOf(page), new RegExp(`<ul class="picker" aria-label="Roles">${NOTE}</ul>`), hash + ": the line alone");
    assert.doesNotMatch(panelOf(page), /<button|No role by that name/, hash + ": nothing to press or Tab to");
    // The whole name and a space is plain text here; the thread's own role is still a pick.
    typeIn(page, ta, "ign ");
    assert.equal(page.run("state.panel"), null);
    typeIn(page, ta, "and @");
    await page.click({ dataset: { tag: "coordinator" } });
    assert.equal(ta.value, "@design and @coordinator ");
    page.run(`data["direct/coordinator"] && (data["direct/coordinator"].standing = 90)`);
    await page.click({ dataset: { send: id }, disabled: false });
    assert.deepEqual(posts.pop(), ["api/topics/90/reply", { text: "@design and @coordinator", reply_to: null, tags: ["coordinator"], cc: [] }, false], hash);
  }
});

test("a draft restored into a Direct box drops its picks of other roles and keeps its text", async () => {
  for (const [hash, id] of [["#dm/coordinator", "dm.coordinator"], ["#dm/coordinator/topic/90", "90"]]) {
    const posts = [], store = new Map(), text = "@design cc @flywheel cc @coordinator look";
    store.set(`yard.picks.${id}`, JSON.stringify([{ kind: "tag", name: "design", at: 0 }, { kind: "cc", name: "flywheel", at: 8 }, { kind: "cc", name: "coordinator", at: 21 }]));
    const page = await liveAt(hash, posts, undefined, { store });
    page.run(`draft.set(${JSON.stringify(id)}, ${JSON.stringify(text)})`);
    page.run(`data["direct/coordinator"] && (data["direct/coordinator"].standing = 90)`);
    box(page, id, text);
    page.run("syncComposer()");
    assert.doesNotMatch(page.el(".cfoot").innerHTML, /Design|Flywheel/, hash + ": the line names no other role");
    await page.click({ dataset: { send: id }, disabled: false });
    assert.deepEqual(posts.pop(), ["api/topics/90/reply", { text, reply_to: null, tags: [], cc: ["coordinator"] }, false], hash);
  }
});

test("a pick of another role dropped from a Direct box stays dropped when the thread moves to General", async () => {
  const posts = [], store = new Map(), text = "@design look";
  store.set("yard.picks.90", JSON.stringify([{ kind: "tag", name: "design", at: 0 }]));
  const page = await liveAt("#dm/coordinator/topic/90", posts, undefined, { store });
  page.run(`draft.set("90", ${JSON.stringify(text)})`);
  page.run(`data["direct/coordinator"] && (data["direct/coordinator"].standing = 90)`);
  box(page, "90", text);
  page.run("syncComposer()");
  page.run(`data["topics/90"].members = ["owner", "coordinator", "design"]`);
  page.run("syncComposer()");
  await page.click({ dataset: { send: "90" }, disabled: false });
  assert.deepEqual(posts.pop(), ["api/topics/90/reply", { text, reply_to: null, tags: [], cc: [] }, false]);
});

test("in a channel thread and a new thread's box the panel lists every role, each with Copy", async () => {
  const all = ["surveyor", "flywheel", "switchyard", "coordinator", "design"];
  for (const [hash, id] of [["#w/fiber-cutover/topic/30", "30"], ["#needs/topic/10", "10"], ["#dm/design/new/thread", "new"], ["#needs/new/thread", "new"]]) {
    for (const open of [liveAt, phoneAt]) {
      const page = await open(hash, []);
      typeIn(page, boxNow(page, id), "@");
      assert.deepEqual(rowsOf(page), all, hash);
      assert.deepEqual([...panelOf(page).matchAll(/data-cc="([^"]*)"/g)].map(m => m[1]), all, hash);
      assert.doesNotMatch(panelOf(page), /class="note"/, hash);
    }
  }
});

test("Enter sends and Shift+Enter makes a new line; Enter while composing or on a touch keyboard does not send", async () => {
  const page = boot({ fixtures: true, fetch: down });
  const act = (key, ctx, mods = {}) => page.run(`keyAction(${JSON.stringify({ key, ...mods })}, ${JSON.stringify({ typing: true, composer: true, sheet: false, g: false, touch: false, ...ctx })})`);
  assert.equal(act("Enter", {}), "send");
  assert.equal(act("Enter", {}, { shiftKey: true }), null);
  assert.equal(act("Enter", {}, { isComposing: true }), null);
  assert.equal(act("Enter", {}, { keyCode: 229 }), null);
  assert.equal(act("Enter", { touch: true }), null);
  assert.equal(act("Enter", { composer: false }), null, "another field");
  assert.equal(act("j", {}), null, "typing reaches the box");
  for (const [touch, mods, sends] of [[false, {}, 1], [false, { shiftKey: true }, 0], [true, {}, 0], [false, { isComposing: true }, 0]]) {
    const p = await at("#needs/topic/10", { touch });
    p.document.activeElement = box(p, 10, "hi");
    const e = p.key("Enter", mods);
    assert.equal(p.el("#thread [data-send]").clicked || 0, sends, JSON.stringify({ touch, mods }));
    assert.equal(e.prevented, sends === 1);
  }
});

test("no Done control is on a row, in a swipe, in the thread's bar or in a done entry, and Done leaves no Undo line (Amendment 2026-12-08 (22))", async () => {
  for (const open of [liveAt, phoneAt]) {
    const page = await open("#needs/topic/10", []);
    assert.doesNotMatch(page.el("#list").innerHTML, /data-done=|aria-label="Done"/);
    assert.doesNotMatch(page.el("#thread").innerHTML.match(/<header class="one">[\s\S]*?<\/header>/)[0], /data-done=|Done/);
  }
});

test("Mute and Unmute are one control on each row and in the thread's ⋯ menu", async () => {
  const posts = [];
  const page = await liveAt("#needs/topic/75", posts);
  await page.click({ dataset: { more: "75" } });
  assert.match(page.el("#sheet-body").innerHTML, /data-mute="75" data-muted="true">Unmute</);
  assert.match(page.el("#list").innerHTML, /data-mute="10" data-muted="false" aria-label="Mute"/);
  await page.click({ dataset: { mute: "75", muted: "true" } });
  await page.click({ dataset: { mute: "10", muted: "false" } });
  assert.deepEqual(posts, [["api/topics/75/mute", { muted: false }, false], ["api/topics/10/mute", { muted: true }, false]]);
});

test("New thread is an empty thread with the box only, opens with its channel picked, and sends where the picks say", async () => {
  const posts = [];
  const page = await liveAt("#w/eval/new/thread", posts);
  const html = page.el("#thread").innerHTML;
  assert.match(html, /New thread/);
  assert.doesNotMatch(html, /data-menu=|class="chips?"|class="pick|Piece of work|will place this/);
  assert.match(html, /placeholder="Message, # a channel, or @ a role"/);
  assert.equal(page.run(`draft.get("new")`), "#eval ");
  typeIn(page, boxNow(page, "new"), "Can passkeys sync?");
  await page.click({ dataset: { send: "new" }, disabled: false });
  assert.deepEqual(posts, [["api/topics", { text: "#eval Can passkeys sync?", work: "eval", to: null, tags: [], cc: [], continues: null }, false]]);
  assert.equal(page.ctx.location.hash, "w/eval/topic/99");
});

test("a done thread has a box that reopens it; it and the one continuing it link to each other; Continue starts a thread that continues it", async () => {
  const posts = [];
  const page = await liveAt("#w/identities/topic/80", posts);
  let html = page.el("#thread").innerHTML;
  assert.doesNotMatch(html.match(/<header class="one">[\s\S]*?<\/header>/)[0], /Done/, "no Done in the header: how a done thread is drawn is Console 63");
  assert.match(html, /Continued in <a href="#w\/identities\/topic\/85">Sign-in page, second pass<\/a>/);
  assert.match(html, /<textarea[^>]*aria-label="Write in this thread, which reopens it"/);
  await page.click({ dataset: { more: "80" } });
  assert.deepEqual([...page.el("#sheet-body").innerHTML.matchAll(/<button[^>]*>([\s\S]*?)<\/button>/g)].map(m => m[1].replace(/<[^>]+>/g, "").trim()), ["Summarise", "Continue in a new thread", "Your picture", "Cancel"]);
  page.el("#sheet").close();
  typeIn(page, boxNow(page, 80), "One more thing");
  await page.click({ dataset: { send: "80" }, disabled: false });
  assert.equal(posts.shift()[0], "api/topics/80/reply", "the owner's reply to a done thread is sent; the server reopens it");
  page.go("w/identities/topic/85"); await settle();
  assert.match(page.el("#thread").innerHTML, /Continues <a href="#w\/identities\/topic\/80">Sign-in page wording<\/a>/);
  page.go("w/identities/topic/80"); await settle();
  await page.click({ dataset: { continue: "80" } });
  page.go(page.ctx.location.hash); await settle();
  assert.match(page.el("#thread").innerHTML, /Continues “Sign-in page wording”/);
  typeIn(page, boxNow(page, "new"), "Second pass");
  await page.click({ dataset: { send: "new" }, disabled: false });
  assert.deepEqual(posts[0], ["api/topics", { text: "#identities Second pass", work: "identities", to: null, tags: [], cc: [], continues: 80 }, false]);
});

test("Move places a thread in a piece of work after a confirm", async () => {
  const posts = [];
  const page = await liveAt("#w/flaky-tests/topic/50", posts);
  await page.click({ dataset: { more: "50" } });
  assert.match(page.el("#sheet-body").innerHTML, /data-move="50">Move</, "Move is in the thread's ⋯ menu");
  await page.click({ dataset: { move: "50" } });
  assert.match(page.el("#sheet-body").innerHTML, /It leaves Flaky tests/);
  page.el('input[name="pick"]:checked').value = "fiber-cutover";
  await page.click({ dataset: { sheet: "ok" }, disabled: false });
  assert.deepEqual(posts, [["api/topics/50/place", { work: "fiber-cutover" }, false]]);
});

test("New piece of work opens on the session; a new stream asks to confirm and is signed", async () => {
  const posts = [];
  const page = await liveAt("#needs/new/work", posts, () => ({ ok: true, text: "done", slug: "release-2" }));
  assert.match(page.el("#thread").innerHTML, /<label for="nw-name">Name<\/label>/);
  page.el("#nw-name").value = "Release 2"; page.el("#nw-scope").value = "Notes for release 2.";
  await page.click({ dataset: { openWork: "" } });
  assert.deepEqual(posts, [["api/works", { name: "Release 2", scope: "Notes for release 2.", stream: false }, false]]);
  assert.equal(page.ctx.location.hash, "w/release-2");
  page.el("#nw-stream").checked = true; page.el("#nw-keeper").value = "flywheel";
  await page.click({ dataset: { openWork: "" } });
  assert.match(page.el("#sheet-body").innerHTML, /Keep list/);
  await page.click({ dataset: { sheet: "ok" }, disabled: false });
  assert.deepEqual(posts.slice(1), [["auth/challenge", "/api/works", false], ["api/works", { name: "Release 2", scope: "Notes for release 2.", stream: true, keeper: "flywheel" }, true]]);
});

test("keys: g then n, g or s switch view; the removed tabs' keys are gone", async () => {
  const page = await at("#needs/topic/10");
  for (const [k, h] of [["g", "general"], ["s", "system"], ["n", "inbox"]]) { page.key("g"); page.key(k); assert.equal(page.ctx.location.hash, h); page.go(h); }
  const act = (key, g) => page.run(`keyAction(${JSON.stringify({ key })}, ${JSON.stringify({ typing: false, composer: false, sheet: false, g, touch: false })})`);
  assert.equal(act("a", true), null, "g then a");
  assert.equal(act("t", true), "ticket", "g then t opens the ticket box");
  assert.notEqual(act("r", true), "view:roles");
  assert.equal(act("j", false), "next");
  assert.equal(act("?", false), "help");
  assert.equal(page.run(`keyAction({ key: "r" }, { typing: false, composer: false, sheet: false, g: false, touch: false, post: true })`), null, "D-389-1: r on a focused post does nothing");
  assert.equal(act("r", false), "reply", "r off a post still writes in the open thread");
  assert.match(fs.readFileSync(path.join(__dirname, "app.css"), "utf8"), /\.post\.marked, \.question\.marked \{/, "a folded question card takes the mark too");
  page.go("needs/topic/10"); await settle();
  page.key("Escape");
  assert.equal(page.ctx.location.hash, "inbox");
});

test("every control has a name a screen reader announces, and focus is visible", async () => {
  const css = fs.readFileSync(path.join(__dirname, "app.css"), "utf8");
  assert.match(css, /:focus-visible \{ outline: 3px solid/);
  const htmls = [];
  for (const h of ["#needs/topic/10", "#w/fiber-cutover/topic/30", "#w/identities/topic/80", "#w/eval/new/thread", "#needs/new/work", "#dm/coordinator"]) {
    const page = await at(h);
    page.input(box(page, "x", "@"), "@"); await page.click({ dataset: { menu: "role" } });
    htmls.push(page.el("#nav").innerHTML, page.el("#list").innerHTML, page.el("#thread").innerHTML, page.el(".ctop").innerHTML);
  }
  for (const html of htmls) for (const [, attrs, inner] of html.matchAll(/<button\b([^>]*)>([\s\S]*?)<\/button>/g)) {
    const name = /aria-label="[^"]+"/.test(attrs) ? "label" : inner.replace(/<svg[\s\S]*?<\/svg>/g, "").replace(/<[^>]+>/g, "").trim();
    assert.ok(name, `a button with no name: <button${attrs}>${inner}`);
  }
  for (const html of htmls) for (const [, id] of html.matchAll(/<(?:input|select) [^>]*id="([^"]+)"/g)) assert.match(html, new RegExp(`<label[^>]*for="${id}"|<label[^>]*>[^<]*<input[^>]*id="${id}"`), id);
});

test("at 1440 and 900 the page has three columns, and at 390 a row of chips and a thread that covers the list", async () => {
  const css = fs.readFileSync(path.join(__dirname, "app.css"), "utf8");
  // The left column, its handle, the list, the thread's handle (0 while no channel stands beside a thread), the thread.
  assert.match(css, /\.app \{ display: grid; grid-template-columns: var\(--nav-w, 216px\) 8px 348px 0 minmax\(0, 1fr\);/);
  assert.match(css, /@media \(max-width: 1100px\) \{ \.app \{ grid-template-columns: var\(--nav-w, 216px\) 8px 300px 0 minmax\(0, 1fr\); \} \}/);
  const phone = css.slice(css.indexOf("@media (max-width: 899px)"));
  assert.match(phone, /\.work \{ flex-direction: row;/);
  assert.match(phone, /body\.open \.work, body\.open \.threads \{ display: none; \}/);
  assert.match(phone, /min-height: 44px/);
  for (const w of [true, false]) {
    const page = await at("#needs/topic/10", { wide: w });
    assert.equal(page.document.body.classList.contains("open"), true);
    assert.equal(page.el("#app").dataset.view, "threads");
    assert.equal(page.el("#list").inert, !w, "the covered list is inert on a phone");
    assert.match(page.el("#nav").innerHTML, /data-go="inbox" aria-current="true"/);
    assert.match(page.el("#list").innerHTML, /data-id="10" aria-current="true"/);
    page.go("needs"); await settle();
    assert.equal(page.document.body.classList.contains("open"), false);
    assert.equal(page.el("#list").inert, false);
  }
  const sys = await at("#system");
  assert.equal(sys.el("#app").dataset.view, "pane", "System spans the list and thread columns");
  assert.match(sys.el("#thread").innerHTML, /class="sysgrid"/);
});

test("the hash names the view and the open item, and a bad hash falls back to Needs you", () => {
  const page = boot({ fixtures: true, fetch: down });
  const parse = h => JSON.parse(page.run(`JSON.stringify(parseRoute(${JSON.stringify(h)}))`));
  assert.deepEqual(parse("#inbox/topic/12"), { view: "inbox", open: { kind: "topic", id: "12" } });
  assert.deepEqual(parse("#needs/topic/12"), { view: "inbox", open: { kind: "topic", id: "12" } }, "an old #needs link opens Inbox");
  assert.deepEqual(parse("#w/fiber-cutover/topic/30"), { view: "w/fiber-cutover", open: { kind: "topic", id: "30" } });
  assert.deepEqual(parse("#dm/design/r/design"), { view: "dm/design", open: { kind: "r", id: "design" } });
  assert.deepEqual(parse("#general/new/thread"), { view: "general", open: { kind: "new", id: "thread" } });
  assert.deepEqual(parse("#general/new/x"), { view: "general", open: null });
  assert.deepEqual(parse("#tickets"), { view: "inbox", open: null });
  assert.deepEqual(parse(""), { view: "inbox", open: null });
  assert.equal(page.run(`routeOf("w/a b", { kind: "topic", id: "3" })`), "w/a%20b/topic/3");
});

test("a draft survives switching to another thread and back", async () => {
  const page = await at("#needs/topic/10");
  page.input({ dataset: { draft: "10" }, value: "half a thought" });
  page.go("needs/topic/30"); await settle();
  assert.doesNotMatch(page.el("#thread").innerHTML, /half a thought/);
  page.go("needs/topic/10"); await settle();
  assert.match(page.el("#thread").innerHTML, /half a thought/);
});

test("a poll redraws the posts of the open thread and leaves the composer alone", async () => {
  const page = await at("#needs/topic/10");
  page.el("#thread").dataset.state = "open"; page.el("#thread").dataset.topic = "10";
  page.el("#thread").innerHTML = "COMPOSER KEPT";
  page.run("renderOpen(false)");
  assert.equal(page.el("#thread").innerHTML, "COMPOSER KEPT");
  assert.match(page.el("#posts").innerHTML, /id="post-12"/);
});

test("a write's text clears only when what was sent is still in the box", async () => {
  let release;
  const gate = new Promise(r => { release = r; });
  const page = boot({ fixtures: false, wide: true, hash: "#needs/topic/10", fetch: async (url, opt) => opt && opt.method === "POST" ? gate : live([])(url, opt) });
  await settle();
  const ta = box(page, 10, "first");
  page.input(ta);
  const sending = page.click({ dataset: { send: "10" }, disabled: false });
  await tick();
  ta.value = "first, and more"; page.input(ta);
  release({ ok: true, status: 200, json: async () => ({ ok: true }) });
  await sending;
  assert.equal(ta.value, "first, and more");
  assert.equal(page.store.get("yard.draft.10"), "first, and more");
  ta.value = "second"; page.input(ta);
  const page2 = boot({ fixtures: false, wide: true, hash: "#needs/topic/10", fetch: live([]) });
  await settle();
  const ta2 = box(page2, 10, "done now"); page2.input(ta2);
  await page2.click({ dataset: { send: "10" }, disabled: false });
  assert.equal(ta2.value, "");
  assert.equal(page2.store.has("yard.draft.10"), false);
});


/* ---------- review fixes ---------- */
const countWrites = el => { let html = el.innerHTML, writes = 0; Object.defineProperty(el, "innerHTML", { get: () => html, set: v => { writes++; html = v; }, configurable: true }); return () => writes; };
const post = (o = {}) => ({ id: 5, at: 1, sender: "design", kind: "reply", headline: null, text: "x", tags: [], cc: [], reply_to: null, answered: null, question: null, to: null, ...o });

const systemWith = (posts, change) => async (url, opt) => {
  const u = String(url).replace("https://yard.example/", "");
  if (u === "api/system" && !(opt && opt.method === "POST")) { const j = fixture("system.json"); change(j); const text = JSON.stringify(j); return { ok: true, status: 200, text: async () => text }; }
  return live(posts)(url, opt);
};
async function systemAt(change, posts = []) {
  const page = boot({ fixtures: false, fetch: systemWith(posts, change), hash: "#system", wide: true });
  await settle();
  return page;
}

test("System lists each open wait condition with its tickets, and says None without one", async () => {
  const page = await liveAt("#system", []);
  const html = page.el("#thread").innerHTML;
  assert.match(html, /Waits that clear by themselves/);
  assert.match(html, /github: 2 tickets wait since[^<]*Switchyard was told/);
  assert.match(html, /main:example\/yard: 1 ticket waits since[^<]*no alert yet/);
  assert.match(html, /Failed: test \(run 7 on ubuntu-latest\)\./);
  const none = await systemAt(j => { j.conditions = []; });
  assert.match(none.el("#thread").innerHTML, /Waits that clear by themselves<\/h3><p>None\.<\/p>/);
});

test("System keeps Pause, Resume, restart role, restart workers and stop lane", async () => {
  const posts = [];
  const page = await liveAt("#system", posts);
  const html = page.el("#thread").innerHTML, on = fixture("system.json").launching.on;
  for (const k of ["pause", "resume", "restart-role", "restart-workers", "stop-lane"]) assert.match(html, new RegExp(`data-action="${k}"`));
  assert.match(html, new RegExp(`data-action="${on ? "resume" : "pause"}"[^>]*disabled`));
  await page.click({ dataset: { action: "restart-workers" } });
  assert.equal(page.el("#sheet").open, true);
  assert.match(page.el("#sheet-body").innerHTML, /Restart yardd's workers/);
});

test("System shows the cards, today's merges from nav, and held workers at the top", async () => {
  const page = await liveAt("#system", []);
  const html = page.el("#thread").innerHTML;
  for (const h of ["Today", "Main branch", "Workers", "Subscriptions", "Store", "Answers recorded for you", "Controls"]) assert.match(html, new RegExp(`<h3>${h}</h3>`));
  assert.match(html, /<p class="big">31<\/p><p>merged\. 1 is merging now, 2 are waiting on CI\.<\/p>/, "merged_today from nav, merging from system");
  assert.match(html, /<dt>Stuck over an hour<\/dt><dd class="bad">1<\/dd>/);
  assert.match(html, /<dt>On you<\/dt><dd>1<\/dd><dt>On a role<\/dt><dd>1<\/dd><dt>On a blocker<\/dt><dd>1<\/dd>/);
  assert.match(html, /2 tickets are waiting on someone and still holding a worker\./);
  assert.ok(html.indexOf('class="held"') < html.indexOf("<h2>System</h2>"), "the held line is at the top");
  assert.match(html, /Yard: Red for 12 minutes today/);
  assert.doesNotMatch(html, /Yard is paused/, "a running yard has no banner");
  const unserved = await systemAt(j => { delete j.merging; delete j.stuck; delete j.waiting; });
  const bare = unserved.el("#thread").innerHTML;
  assert.match(bare, /<p class="big">31<\/p><p>merged\.<\/p>/, "a card or line whose field is not served is left out");
  assert.doesNotMatch(bare, /Waiting on someone|Stuck over an hour/);
  const one = await systemAt(j => { j.hosts[0].lanes_held_parked = 1; });
  assert.match(one.el("#thread").innerHTML, /1 ticket is waiting on someone and still holding a worker\./);
  const none = await systemAt(j => { j.hosts.forEach(h => { h.lanes_held_parked = 0; }); });
  assert.doesNotMatch(none.el("#thread").innerHTML, /holding a worker/);
});

test("System's Workers card gives a host's worker token one line and a refused worker its reason, the bad ones in the warning colour", async () => {
  const soon = await systemAt(() => {});
  assert.match(soon.el("#thread").innerHTML, /<dt>Mac, worker token<\/dt><dd class="">Worker token expires in 3 days<\/dd>/);
  assert.doesNotMatch(soon.el("#thread").innerHTML, /Box, worker token|worker refused/, "a token with more than 7 days left, or a worker that registered, says nothing");
  assert.match((await systemAt(j => { j.hosts[1].worker_token = { state: "not_issued" }; })).el("#thread").innerHTML, /<dd class="">Worker token not issued<\/dd>/);
  const why = "worker build 170a8577 speaks protocol 0; yardd 1232c6ff needs 1: upgrade the worker";
  assert.match((await systemAt(j => { j.hosts[1].worker.refused = why; })).el("#thread").innerHTML, new RegExp(`<dt>Mac, worker refused</dt><dd class="bad">${why}</dd>`));
  assert.match((await systemAt(j => { j.hosts[1].worker_token = { state: "expired" }; })).el("#thread").innerHTML, /<dd class="bad">Worker token expired<\/dd>/);
});

test("System's Workers card names a host that serves none of the ready repos, in the warning colour (D-820-1)", async () => {
  assert.doesNotMatch((await systemAt(() => {})).el("#thread").innerHTML, /takes nothing/, "a host serving a ready repo says nothing");
  const none = await systemAt(j => { j.hosts[1].serves_none = "Serves none of yard (no clone)"; });
  assert.match(none.el("#thread").innerHTML, /<dt>Mac, takes nothing<\/dt><dd class="bad">Serves none of yard \(no clone\)<\/dd>/);
});

test("System states each role with no daily budget whose posts started nothing, at the top", async () => {
  const page = await liveAt("#system", []);
  const html = page.el("#thread").innerHTML;
  assert.match(html, /Design has no daily budget: 3 posts to it since \d\d:\d\d started nothing\./);
  assert.ok(html.indexOf("no daily budget") < html.indexOf("<h2>System</h2>"), "the line is at the top");
  assert.match(html, /Surveyor has not placed <a href="#system\/topic\/430">a thread you started at \d\d:\d\d<\/a> or brought anyone in\./);
  const one = await systemAt(j => { j.trouble = [{ kind: "unstarted", role: "flywheel", count: 1, since: 1796205000000, topic: null }]; });
  assert.match(one.el("#thread").innerHTML, /Flywheel has no daily budget: 1 post to it since/);
  const none = await systemAt(j => { j.trouble = []; });
  assert.doesNotMatch(none.el("#thread").innerHTML, /no daily budget/);
});

test("System states a nightly backup push that failed, and one that has not worked in 25 hours, at the top", async () => {
  const page = await systemAt(j => { j.trouble = [
    { kind: "backup_push", role: null, count: 2, since: 1796205000000, topic: null },
    { kind: "backup_push_stale", role: null, count: 1, since: 1796200000000, topic: null },
  ]; });
  const html = page.el("#thread").innerHTML;
  assert.match(html, /The nightly backup push has failed at 2 destinations since \d\d:\d\d\./);
  assert.match(html, /No nightly backup push has worked since \d\d:\d\d\./);
  assert.ok(html.indexOf("nightly backup push") < html.indexOf("<h2>System</h2>"), "the lines are at the top");
  const one = await systemAt(j => { j.trouble = [{ kind: "backup_push", role: null, count: 1, since: 1796205000000, topic: null }]; });
  assert.match(one.el("#thread").innerHTML, /failed at 1 destination since/);
});

test("a paused yard is stated at the top with who paused and why, and the time once launching.since is served", async () => {
  const page = await systemAt(j => { j.launching = { on: false, paused_by: "owner", reason: "Upgrading the box tonight." }; });
  let html = page.el("#thread").innerHTML;
  assert.match(html, /<b>Yard is paused\.<\/b> You paused it: “Upgrading the box tonight\.”/);
  assert.ok(html.indexOf("Yard is paused") < html.indexOf("<h2>System</h2>"));
  assert.match(html, /Paused\. Trouble still shows up/);
  assert.match(html, /data-action="pause"[^>]*disabled/);
  const since = await systemAt(j => { j.launching = { on: false, paused_by: "red-main", reason: null, since: 1796210000000 }; });
  html = since.el("#thread").innerHTML;
  assert.match(html, /A red main branch paused it at \d\d:\d\d\./);
});

test("System reads merging, stuck and waiting when served, and counts waiting by kind", async () => {
  const page = await systemAt(j => {
    j.merging = { now: 4, waiting: 9 }; j.stuck = 1;
    j.waiting = [
      { ticket: "t-7", title: "Box paths", kind: "owner", on: "owner", since: 1796210000000 },
      { ticket: "t-8", title: "Lane cap", kind: "role", on: "flywheel", since: 1796210000000 },
      { ticket: "t-9", title: "Fonts", kind: "blocker", on: "t-3, t-4", since: 1796210000000 },
      { ticket: "t-10", title: "Keys", kind: "blocker", on: "t-3", since: 1796210000000 }];
  });
  const html = page.el("#thread").innerHTML;
  assert.match(html, /merged\. 4 are merging now, 9 are waiting on CI\./);
  assert.match(html, /<dt>Stuck over an hour<\/dt><dd class="bad">1<\/dd>/);
  assert.match(html, /<dt>On you<\/dt><dd>1<\/dd><dt>On a role<\/dt><dd>1<\/dd><dt>On a blocker<\/dt><dd>2<\/dd>/);
  assert.match(html, /Lane cap<\/a>: on flywheel/);
  assert.match(html, /Fonts<\/a>: blocked by t-3, t-4/);
});

test("Answers recorded for you lists each with its words, who and when; Not what I said retracts after a confirm", async () => {
  const posts = [];
  const page = await liveAt("#system", posts);
  const html = page.el("#thread").innerHTML;
  assert.match(html, /<div class="said md"><p>Yes, ship it without the flag\.<\/p>\s*<\/div><p>Recorded by Surveyor, said [^<]*\d\d:\d\d\. Holds\./);
  assert.ok(html.indexOf("ship it without") < html.indexOf("Use the second disk"), "newest first, as served");
  assert.match(html, /data-retract="D-118-2"/);
  assert.doesNotMatch(html, /data-retract="D-P412-1"/, "a retracted answer offers no second retract");
  assert.match(html, /href="#system\/topic\/412"/);
  await page.click({ dataset: { retract: "D-118-2" } });
  assert.equal(page.el("#sheet").open, true);
  assert.equal(posts.length, 0, "nothing goes out before the confirm");
  await page.click({ dataset: { sheet: "ok" } });
  assert.deepEqual(posts.map(p => p[0]), ["api/decisions/D-118-2/retract"]);
  assert.deepEqual(posts[0][1], {});
  assert.equal(page.document.title, `(${fixture("nav.json").needs_you}) Yard`, "the title counts what nav counts")
});

/* ---------- Console 34: answered questions and the confirm card ---------- */
test("the confirm card at 390px: what was asked leads, then the words, what it covers with its keep-list item, its life and who recorded it; Confirm and Not what I said send their writes", async () => {
  const posts = [];
  const page = await liveAt("#system", posts, undefined, { wide: false, now: 1796211000000 + 864e5 });   // the day after it was said: the time shows whatever the year
  const html = page.el("#thread").innerHTML;
  const card = html.split("<li ").find(li => li.includes('"D-131-1"')) || "";
  assert.match(card, /^data-state="pending" class="confirm"><p class="asked">May I rotate the deploy key for the docs repo\?<\/p><div class="said md"><p>Yes, rotate the deploy key\.<\/p>\s*<\/div>\s*<dl class="kv"><dt>Covers<\/dt><dd>rotating the docs repo&#39;s deploy key, once\. Keep list: credentials\.<\/dd><dt>Lasts<\/dt><dd>Once<\/dd><dt>Recorded by<\/dt><dd>Coordinator, said [^<]*\d\d:\d\d<\/dd><\/dl>/,
    "five facts in order, asked first with no other title; the keep-list item ends the covers line");
  assert.deepEqual([...card.matchAll(/<button[^>]*>([^<]*)<\/button>/g)].map(m => m[1]), ["Confirm", "Not what I said"]);
  assert.doesNotMatch(card, /<dt>Keep|<dt>Asked|<dt>For/, "no sixth fact");
  // With no keep-list item the covers line is the covers alone, and nothing is drawn for the item.
  const plain = page.run(`answerRow(${JSON.stringify({ ...fixture("system.json").recorded_answers[0], keep_list: null, covers: "merging t-9." })})`);
  assert.match(plain, /<dt>Covers<\/dt><dd>merging t-9\.<\/dd>/);
  assert.doesNotMatch(plain, /Keep list/);

  await page.click({ dataset: { confirmAnswer: "D-131-1" } });
  assert.equal(page.el("#sheet").open, true);
  assert.equal(posts.length, 0, "nothing goes out before the sheet's confirm");
  await page.click({ dataset: { sheet: "ok" } });
  assert.deepEqual(posts, [["auth/challenge", "/api/decisions/D-131-1/confirm", false], ["api/decisions/D-131-1/confirm", {}, true]], "Confirm is a one-use write");
  posts.length = 0;
  await page.click({ dataset: { retract: "D-131-1" } });
  assert.equal(page.el("#sheet").open, true);
  assert.equal(posts.length, 0);
  await page.click({ dataset: { sheet: "ok" } });
  assert.deepEqual(posts, [["api/decisions/D-131-1/retract", {}, false]], "Not what I said retracts, a session write");
});

test("an answered question is one row with no yellow edge: a tick, the question, the chosen option and Show, which unfolds the whole card", async () => {
  const page = await at("#w/fiber-cutover/topic/30", { wide: false });
  const q = postOf(page.el("#thread").innerHTML, 34);
  assert.match(q, /<section class="question done folded"[^>]*><div class="qrow"><span class="qtick" role="img" aria-label="Answered">[^]*?<p class="head">[^<]+<\/p><span class="qchip">A\. Move now with 2 workers<\/span><button type="button" class="qshow" data-unfold="34" aria-expanded="false">Show<\/button><\/div>/);
  assert.doesNotMatch(q, /owed|class="opt|data-pick/, "folded: no yellow edge, no option, nothing to press");
  await page.click({ dataset: { unfold: "34" } });
  const open = postOf(page.el("#posts").innerHTML, 34);
  assert.doesNotMatch(open, /owed|data-pick/, "unfolded: still no yellow edge or answer buttons");
  assert.equal((open.match(/class="opt/g) || []).length, page.run(`data["topics/30"].posts.find(p => p.id === 34).question.options.length`), "every option shows");
  assert.match(open, /aria-expanded="true">Hide</);
});

test("a pending answer's confirm card and the other recorded answers show the buttons their state allows", async () => {
  const posts = [];
  const page = await liveAt("#system", posts);
  const html = page.el("#thread").innerHTML;
  const row = id => html.split("<li ").find(li => li.includes(`"${id}"`)) || "";
  const pending = row("D-131-1");
  assert.match(pending, /data-confirm-answer="D-131-1"/);
  assert.match(pending, /data-retract="D-131-1"/);
  assert.doesNotMatch(pending, /data-end-answer/, "a pending record is confirmed or retracted, not ended");
  const standing = row("D-P301-1");
  assert.match(standing, /<dt>Lasts<\/dt><dd>Standing, until the docs move to their own repo<\/dd>/);
  assert.match(standing, /data-retract="D-P301-1"/);
  assert.match(standing, /data-end-answer="D-P301-1"/);
  assert.doesNotMatch(standing, /data-confirm-answer/);
  assert.doesNotMatch(row("D-P412-1"), /<button/, "a record that neither holds nor waits has no button");
  assert.match(html, /One waits for you to confirm what was recorded\./);

  await page.click({ dataset: { confirmAnswer: "D-131-1" } });
  assert.equal(page.el("#sheet").open, true);
  assert.match(page.el("#sheet-body").innerHTML, /May I rotate the deploy key for the docs repo\?/);
  assert.equal(posts.length, 0, "nothing goes out before the confirm");
  await page.click({ dataset: { sheet: "ok" } });
  assert.deepEqual(posts, [["auth/challenge", "/api/decisions/D-131-1/confirm", false], ["api/decisions/D-131-1/confirm", {}, true]], "Confirm is a one-use write");

  posts.length = 0;
  await page.click({ dataset: { endAnswer: "D-P301-1" } });
  assert.equal(page.el("#sheet").open, true);
  assert.equal(posts.length, 0);
  await page.click({ dataset: { sheet: "ok" } });
  assert.deepEqual(posts.map(p => p[0]), ["api/decisions/D-P301-1/end"], "End is a session write");
  assert.deepEqual(posts[0][1], {});
});

test("Needs you names the answers that wait to be confirmed, and links to System", async () => {
  const page = await liveAt("#needs", []);
  assert.match(page.el("#list").innerHTML, /<a href="#system">An answer a role recorded in your name waits for you to confirm\.<\/a>/);
});

test("empty lists say what is true in one line, and an empty piece of work offers New thread", async () => {
  const quiet = JSON.stringify({ ...fixture("nav.json"), pending_answers: 0 });   // no answer waits to be confirmed either
  const empty = async (url, opt) => String(url).endsWith("fixtures/threads.json") ? { ok: true, status: 200, text: async () => '{"topics":[]}' }
    : String(url).endsWith("fixtures/nav.json") ? { ok: true, status: 200, text: async () => quiet } : fromFixtures(url, opt);
  const needs = boot({ fixtures: true, fetch: empty, hash: "#needs", wide: true });
  await settle();
  assert.match(needs.el("#list").innerHTML, /<p class="empty">Nothing needs you\.<\/p>/);
  const work = await at("#w/release-notes");
  const html = work.el("#thread").innerHTML;
  assert.match(html, /No threads here yet\./);
  assert.match(html, /data-go="w\/release-notes\/new\/thread">New thread<\/button>/);
  const general = boot({ fixtures: true, fetch: empty, hash: "#general", wide: true });
  await settle();
  assert.match(general.el("#thread").innerHTML, /<p class="empty">No threads here yet\.<\/p>/);
  const dm = await at("#dm/design");
  assert.match(dm.el("#thread").innerHTML, /Nothing between you and design yet\./);
});

/* A live yardd's "All threads" (state=any): newest last post first, 20 to a page below `before`, as yardd pages it. */
function allThreads(threads) {
  const base = live([]), row = fixture("threads.json").topics[0];
  const pageOf = before => {
    const rows = threads.filter(t => !before || t.last_id < Number(before)).sort((a, b) => b.last_id - a.last_id), pg = rows.slice(0, 20);
    return { topics: pg.map(t => ({ ...row, id: t.id, title: `thread ${t.id}`, last_id: t.last_id, last_at: t.last_id * 1000, owes: [], unread: false, state: t.state || "open" })), next_before: rows.length > 20 ? pg[19].last_id : null };
  };
  return async (u, o) => {
    const m = /api\/topics\?all=1&state=any(?:&before=(\d+))?$/.exec(String(u));
    return m ? { ok: true, status: 200, text: async () => JSON.stringify(pageOf(m[1])) } : base(u, o);
  };
}
const listedIds = page => [...page.el("#list").innerHTML.matchAll(/data-row="(\d+)"/g)].map(m => Number(m[1]));
const listOlderCursor = page => (/data-list-older="(\d+)"/.exec(page.el("#list").innerHTML) || [])[1];

test("All threads ends with Show older while next_before is set: 45 threads show 20, then 40, then 45, and the button goes", async () => {
  const threads = Array.from({ length: 45 }, (_, i) => ({ id: i + 1, last_id: 100 + ((i * 7) % 45), state: i % 3 ? "open" : "closed" }));
  const page = boot({ fixtures: false, wide: true, hash: "#all", fetch: allThreads(threads) });
  await settle();
  assert.equal(listedIds(page).length, 20);
  for (const want of [40, 45]) {
    const cursor = listOlderCursor(page);
    assert.ok(cursor, `Show older is offered before ${want}`);
    await page.click({ dataset: { listOlder: cursor } });
    assert.equal(listedIds(page).length, want);
    assert.equal(new Set(listedIds(page)).size, want, "no thread twice");
  }
  assert.doesNotMatch(page.el("#list").innerHTML, /data-list-older/, "the last page has no Show older");
  page.go("#needs"); await settle();
  page.go("#all"); await settle();
  assert.equal(listedIds(page).length, 20, "leaving the view lets the older pages go");
});

test("All threads: a poll while older pages are shown neither drops nor repeats a thread", async () => {
  const threads = Array.from({ length: 45 }, (_, i) => ({ id: i + 1, last_id: 100 + i }));
  const page = boot({ fixtures: false, wide: true, hash: "#all", fetch: allThreads(threads) });
  await settle();
  await page.click({ dataset: { listOlder: listOlderCursor(page) } });
  const before = listedIds(page);
  assert.equal(before.length, 40);
  // A thread on the older page gets a post and a new thread starts: both go to the top, and two threads leave the first page.
  threads.find(t => t.id === 10).last_id = 500;
  threads.push({ id: 46, last_id: 501 });
  await page.run("refresh()"); await settle();
  const after = listedIds(page);
  assert.equal(new Set(after).size, after.length, "no thread twice: " + after);
  for (const id of before.concat([46])) assert.ok(after.includes(id), `thread ${id} is still shown`);
  // Nothing changes: a second poll leaves the same rows.
  await page.run("refresh()"); await settle();
  assert.deepEqual(listedIds(page).sort((a, b) => a - b), after.sort((a, b) => a - b));
});

test("All threads: Show older that lands after a poll moved the first page drops no thread", async () => {
  const threads = Array.from({ length: 45 }, (_, i) => ({ id: i + 1, last_id: i + 1 }));
  let release, held = false;
  const gate = new Promise(r => { release = r; });
  const serve = allThreads(threads);
  const page = boot({ fixtures: false, wide: true, hash: "#all", fetch: async (u, o) => {
    if (held && /state=any&before=26$/.test(String(u))) { const r = await serve(u, o); await gate; return r; }   // the page for the old cursor, answered late
    return serve(u, o);
  } });
  await settle();
  assert.equal(listOlderCursor(page), "26");
  held = true;
  const pressed = page.click({ dataset: { listOlder: "26" } });
  await tick();
  threads.find(t => t.id === 1).last_id = 100; threads.find(t => t.id === 2).last_id = 101;   // the first page now ends at 28
  await page.run("refresh()"); await settle();
  assert.equal(page.run('data["topics?all=1&state=any"].next_before'), 28);
  release(); await pressed;
  const shown = listedIds(page);
  assert.equal(new Set(shown).size, shown.length, "no thread twice: " + shown);
  for (const id of [26, 27]) assert.ok(shown.includes(id), `thread ${id}, which left the first page, is shown`);
  assert.ok(shown.length >= 40, "every thread down to the oldest held is shown: " + shown.length);
});

test("only thread lists read with state=closed or state=any page; the others draw no Show older", async () => {
  const page = await at("#needs");
  for (const [name, paged] of [["topics?all=1&state=any", true], ["topics?work=x&state=closed", true], ["topics?state=open", false], ["topics?general=1", false], ["topics?state=closed&ticket=t-1", false]])
    assert.equal(page.run(`pagedList(${JSON.stringify(name)})`), paged, name);
});

test("All threads says finished channels are included and that a thread you're not in is read-only until you write", async () => {
  const page = await at("#all");
  assert.match(page.el("#list").innerHTML, /finished channels included\. A thread you're not in is read-only until you write in it\./);
});

test("All threads lists done topics and threads the owner is not in, and the latter offer a write that adds the owner", async () => {
  const page = await at("#all");
  const list = page.el("#list").innerHTML;
  const row = id => list.match(new RegExp(`<div class="trow[^"]*" data-row="${id}">[\\s\\S]*?</button>`));
  assert.ok(row(80), "the done topic is listed");
  assert.match(row(80)[0], /class="trow[^"]*is-done/);
  assert.match(row(80)[0], /Done/);
  assert.doesNotMatch(list, /data-done="80"/, "a done topic offers no Done");
  assert.ok(row(50), "a topic the owner is not in is listed");
  assert.match(row(50)[0], /not you/);
  const open = await at("#all/topic/50");
  const thread = open.el("#thread").innerHTML;
  assert.doesNotMatch(thread.match(/<button type="button" class="people"[\s\S]*?<\/button>/)[0], /data-role="owner"/, "the bar's marks hold no owner's mark");
  assert.match(thread, /Writing here adds you to this thread\./);
  assert.match(thread, /Write in this thread, which adds you to it/);
  const mine = await at("#all/topic/10");
  assert.doesNotMatch(mine.el("#thread").innerHTML, /adds you/);
});

test("All threads lists a topic of a finished piece of work that the default lists leave out, and a thread the owner is not in stays read-only until they write", async () => {
  // "gone-work" is in no nav row: a piece of work with no open thread and over 7 days old is not current.
  const finished = { ...fixture("threads.json").topics.find(t => t.id === 80), id: 81, title: "Old migration note", work: "gone-work", closed_post: 83 };
  const withFinished = async (url, opt) => {
    if (!String(url).endsWith("fixtures/threads.json")) return fromFixtures(url, opt);
    const body = fixture("threads.json");
    return { ok: true, status: 200, text: async () => JSON.stringify({ ...body, topics: [...body.topics, finished] }) };
  };
  const all = boot({ fixtures: true, fetch: withFinished, hash: "#all", wide: true });
  await settle();
  assert.match(all.el("#list").innerHTML, /data-row="81"/, "the finished work's topic is listed");
  for (const view of ["#needs", "#general"]) {
    const page = boot({ fixtures: true, fetch: withFinished, hash: view, wide: true });
    await settle();
    assert.doesNotMatch(page.el("#list").innerHTML, /data-row="81"/, `${view} leaves it out`);
  }
  const posts = [];
  const page = await liveAt("#all/topic/50", posts);
  assert.match(page.el("#thread").innerHTML, /Write in this thread, which adds you to it/);
  assert.equal(posts.length, 0, "opening a thread the owner is not in writes nothing");
  assert.ok(!fixture("threads/50.json").members.includes("owner"), "still not a member until the write");
  box(page, 50, "I'm here");
  await page.click({ dataset: { send: "50" }, disabled: false });
  assert.deepEqual(posts.map(p => p[0]), ["api/topics/50/reply"], "the first write goes out");
});

test("the ticket page keeps Answer the question, Stop this lane, the review, the ready note and who decided", async () => {
  let page = await at("#needs/t/t-49");
  let html = page.el("#thread").innerHTML;
  assert.match(html, /data-open="topic" data-id="2">Answer the question/);
  assert.match(html, /data-action="stop-lane" data-lane="t-49"/);
  page = await at("#needs/t/t-56");
  assert.match(page.el("#thread").innerHTML, /Flywheel holds it until t-38 lands/);
  page = await at("#needs/t/t-33");
  assert.match(page.el("#thread").innerHTML, /<h3>Review<\/h3>/);
  page = await at("#needs/t/t-38");
  assert.match(page.el("#thread").innerHTML, /flywheel, ratified by surveyor, /);   // who decided, as the decision row writes it
});

test("a role's post with no headline, in a thread the owner is not in, is drawn whole with no detail fold", async () => {
  const page = await at("#needs");
  const html = page.run(`postHtml(${JSON.stringify(post({ text: "Old heading\nImportant second line" }))}, { posts: [], ids: new Set() })`);
  assert.match(html, /<div class="text md"><p>Old heading<br>\nImportant second line<\/p>/);
  assert.doesNotMatch(html, /<details|Show the detail|class="head"/);
});

test("a card shows its text open and its detail closed under Show the detail, as written and never as Markdown", async () => {
  const page = await at("#needs");
  const card = post({ sender: "yardd", kind: "park", card_rule: true, headline: "Fix it (t-5) is stopped: CI failed",
    text: "Fix it (t-5) is stopped: CI failed\n\nIt waits on **you**.", detail: "reason: ci_failed\nseen: *not* <b>bold</b>" });
  const html = page.run(`postHtml(${JSON.stringify(card)}, { posts: [], ids: new Set() })`);
  assert.match(html, /<p class="head">Fix it \(t-5\) is stopped: CI failed<\/p>/);
  assert.match(html, /<div class="body"><div class="md"><p>It waits on <strong>you<\/strong>\.<\/p>/, "the text is open, in Markdown");
  assert.doesNotMatch(html, /<div class="body">[^]*is stopped: CI failed/, "the first line is not drawn twice");
  assert.match(html, /<details><summary><span class="more">Show the detail<\/span>[^]*<pre class="detail">reason: ci_failed\nseen: \*not\* &lt;b&gt;bold&lt;\/b&gt;<\/pre><\/details>/);
  assert.doesNotMatch(html, /<details open/);
  const none = page.run(`postHtml(${JSON.stringify({ ...card, detail: null })}, { posts: [], ids: new Set() })`);
  assert.doesNotMatch(none, /<details>/);
  assert.match(none, /<div class="body"><div class="md"><p>It waits on <strong>you<\/strong>\./, "a card with no detail still reads its text open");
});

test("a card with no detail, such as a GitHub outage, shows what it means and that nothing is needed, not a closed disclosure", async () => {
  const page = await at("#needs");
  const text = "GitHub has not answered for o/r for 45 minutes\n\n2 tickets wait.\n\nNothing is needed from you: Yard carries on when it answers.";
  const card = post({ sender: "yardd", kind: "alert", card_rule: true, headline: "GitHub has not answered for o/r for 45 minutes", text, detail: null });
  const html = page.run(`postHtml(${JSON.stringify(card)}, { posts: [], ids: new Set() })`);
  assert.match(html, /<div class="body"><div class="md"><p>2 tickets wait\.<\/p>\n?<p>Nothing is needed from you/);
  assert.doesNotMatch(html, /<details/);
  // A post from before cards, with the same shape and no card flag, is drawn whole, with no fold (Amendment 2026-12-07 (16)).
  const old = page.run(`postHtml(${JSON.stringify({ ...card, card_rule: false })}, { posts: [], ids: new Set() })`);
  assert.doesNotMatch(old, /<details/);
  assert.match(old, /<div class="text md"><p>GitHub has not answered for o\/r for 45 minutes<\/p>\n<p>2 tickets wait\.<\/p>/);
});

test("a card's [max_tokens_per_day](#settings) draws as a same-page link, with no new tab and no button", async () => {
  const page = await at("#needs");
  const text = "Builder has used its tokens for today\n\nIts work waits until 05:00.\n\nThe cap is the setting [max_tokens_per_day](#settings).\n\nAsk builder: starts a thread to builder with this card quoted";
  const card = post({ sender: "yardd", kind: "alert", card_rule: true, headline: "Builder has used its tokens for today", text, detail: null });
  const html = page.run(`postHtml(${JSON.stringify(card)}, { posts: [], ids: new Set() })`);
  assert.match(html, /<a href="#settings">max_tokens_per_day<\/a>/);
  assert.doesNotMatch(html, /\]\(#|data-go="settings"|Open Settings/);
  assert.match(html, /data-ask="builder"/);
});

test("Markdown accepts a # route of letters, digits, - _ and /, and still refuses other # addresses and other schemes", async () => {
  const page = boot({ fixtures: true, fetch: down });
  await tick();
  const md = text => page.run(`mdHtml(${JSON.stringify(text)}, new Set())`);
  assert.match(md("[a](#settings)"), /<a href="#settings">a<\/a>/);
  assert.match(md("[a](#w/eval-2_x)"), /<a href="#w\/eval-2_x">a<\/a>/);
  assert.doesNotMatch(md("[a](#set tings) [b](#a.b) [c](#a?b) [d](#)"), /<a /);
  assert.doesNotMatch(md("[a](#x\"onclick=1) [b](#a%20b) [c](#a:b)"), /<a /);
  assert.doesNotMatch(md("[a](javascript:alert(1)) [b](data:text/html,hi) [c](vbscript:x) [d](JaVaScRiPt:alert(1))"), /<a /);
});

test("a card naming a role to ask offers Ask <role>, which starts a thread to it with the card quoted", async () => {
  const page = await at("#needs");
  const card = post({ sender: "yardd", kind: "alert", headline: "Builder failed twice on Fix it (t-5) and was not restarted",
    text: "Builder failed twice on Fix it (t-5) and was not restarted\n\nFlywheel looks at why.\n\nAsk flywheel: starts a thread to flywheel with this card quoted", detail: null });
  const html = page.run(`postHtml(${JSON.stringify(card)}, { posts: [], ids: new Set() })`);
  assert.match(html, /data-ask="flywheel" data-asked="Builder failed twice on Fix it \(t-5\) and was not restarted">Ask flywheel</);
  assert.doesNotMatch(page.run(`postHtml(${JSON.stringify({ ...card, sender: "surveyor" })}, { posts: [], ids: new Set() })`), /data-ask=/);
  await page.click({ dataset: { ask: "flywheel", asked: "Builder failed twice" } });
  page.go(page.ctx.location.hash); await settle();
  assert.equal(page.run(`draft.get("new")`), "> Builder failed twice\n\n@flywheel ");
  assert.deepEqual(JSON.parse(page.run(`JSON.stringify(newThreadTo(boxOf("new")))`)), { work: null, to: "flywheel", tags: [], cc: [] }, "@flywheel is picked: the thread is to it");
  assert.match(page.ctx.location.hash, /new\/thread$/);
});

test("Ask <role> shows for every configured role name, and keeps an unfinished new-thread draft", async () => {
  const page = await at("#needs");
  for (const role of ["2nd-reviewer", "_infra", "-odd", "flywheel"]) {
    const card = post({ sender: "yardd", kind: "alert", headline: "A card", text: `A card\n\nIt means.\n\nAsk ${role}: starts a thread to ${role} with this card quoted`, detail: null });
    const html = page.run(`postHtml(${JSON.stringify(card)}, { posts: [], ids: new Set() })`);
    assert.match(html, new RegExp(`data-ask="${role}"`), role);
  }
  page.run(`draft.set("new", "half a thought")`);
  await page.click({ dataset: { ask: "flywheel", asked: "A card" } });
  page.go(page.ctx.location.hash); await settle();
  assert.equal(page.run(`draft.get("new")`), "> A card\n\n@flywheel half a thought");
  await page.click({ dataset: { ask: "flywheel", asked: "A card" } });
  assert.equal(page.run(`draft.get("new")`), "> A card\n\n@flywheel half a thought", "a second press does not quote twice");
});

test("opening a thread tells yardd the newest post seen, once per post, and again when a post arrives", async () => {
  const posts = [];
  const page = await liveAt("#needs/topic/70", posts);
  const seen = () => posts.seen || [];
  assert.deepEqual(seen(), [["api/topics/70/seen", { post: 71 }, false]]);
  await page.run("refresh()"); await settle();
  assert.equal(seen().length, 1);
  page.run(`data["topics/70"].last_id = 72; markSeen()`); await settle();
  assert.deepEqual(seen().pop(), ["api/topics/70/seen", { post: 72 }, false]);
  assert.equal(page.store.get("yard.seen.70") ?? null, null);   // nothing is kept in the browser
});

test("a seen write refused with sign_in signs in and goes again; the row keeps its unread mark until yardd takes it", async () => {
  const calls = [];
  let session = false;
  const base = live([]);
  const reply = (status, body) => ({ ok: status < 300, status, json: async () => body });
  const page = boot({ fixtures: false, wide: true, hash: "#needs/topic/70", fetch: async (u, o) => {
    const path = String(u).replace("https://yard.example/", "");
    if (o && o.method === "POST") {
      calls.push(path);
      if (path === "auth/login/options") return reply(200, { publicKey: { challenge: "login" } });
      if (path === "auth/login") { session = true; return reply(200, { ok: true }); }
      return session ? reply(200, { ok: true }) : reply(401, { error: "sign_in" });
    }
    return base(u, o);
  } });
  await settle();
  assert.deepEqual(calls, ["api/topics/70/seen", "auth/login/options", "auth/login", "api/topics/70/seen"]);
  assert.equal(page.run("seenOk[70]"), 71);
  // A refused sign-in is not asked again on every poll, and the row stays unread.
  const refused = boot({ fixtures: false, wide: true, hash: "#needs/topic/70", get: async () => { throw new Error("cancelled"); }, fetch: async (u, o) =>
    o && o.method === "POST" ? (/seen$/.test(u) ? reply(401, { error: "sign_in" }) : /auth\/login\/options$/.test(u) ? reply(200, { publicKey: {} }) : reply(500, {})) : base(u, o) });
  await settle();
  refused.run(`data[listSource()].topics.find(t => t.id === 70).unread = true`);
  assert.equal(refused.run(`unread(data[listSource()].topics.find(t => t.id === 70))`), true);
  const asked = refused.run("told[70]");
  await refused.run("refresh()"); await settle();
  assert.equal(refused.run("told[70]"), asked);
});

test("marks: a role is drawn with the glyph and colour nav gives it, the owner and yardd with their fixed glyphs", async () => {
  const page = await liveAt("#needs", []);
  const file = JSON.parse(fs.readFileSync(path.join(__dirname, "marks.json"), "utf8"));
  const surveyor = page.run(`mark("surveyor")`), green = file.colours.find(c => c.name === "green");
  assert.match(surveyor, new RegExp(`style="--role:${green.light};--role-dark:${green.dark}"`), "the light value, and the dark one for a dark device");
  assert.ok(surveyor.includes(`d="${file.glyphs.find(g => g.name === "key").path}"`), "the key glyph");
  assert.doesNotMatch(surveyor, />S</);
  const owner = page.run(`mark("owner")`), yard = page.run(`mark("yardd")`);
  assert.ok(owner.includes(file.fixed.find(g => g.name === "owner").path) && owner.includes(" fixed"));
  assert.ok(yard.includes(file.fixed.find(g => g.name === "yard").path) && yard.includes(" fixed"));
  // Setting a role's mark changes what is drawn.
  page.run(`data.nav.roles.surveyor.mark = { glyph: "star", colour: "violet" }`);
  const picked = page.run(`mark("surveyor")`);
  assert.ok(picked.includes(file.glyphs.find(g => g.name === "star").path));
  assert.match(picked, new RegExp(`--role:${file.colours.find(c => c.name === "violet").light}`));
  // A role named yard is a role: it has its own mark, not yardd's glyph.
  page.run(`data.nav.roles.yard = { mark: { glyph: "star", colour: "teal" } }`);
  const yardRole = page.run(`mark("yard")`);
  assert.ok(yardRole.includes(file.glyphs.find(g => g.name === "star").path) && !yardRole.includes(" fixed"));
  assert.match(yardRole, new RegExp(`--role:${file.colours.find(c => c.name === "teal").light}`));
  // The Direct list's dot carries the colour too.
  assert.match(page.el("#nav").innerHTML, /<i class="dot" data-role="coordinator" style="--role:#[0-9a-f]{6};--role-dark:#[0-9a-f]{6}"/i);
});

test("Direct: a thread that starts after Show older does not drop the one that leaves the newest page", async () => {
  const mk = id => ({ ...fixture("direct/coordinator.json").topics[0], id, title: `thread ${id}` });
  let ids = Array.from({ length: 30 }, (_, i) => i + 1);   // thread ids; pages of 20 by the smallest id, as yardd pages them
  const pageOf = before => {
    const all = ids.filter(i => !before || i < Number(before)).sort((a, b) => b - a), pg = all.slice(0, 20).reverse();
    return { role: "coordinator", topics: pg.map(mk), next_before: all.length > 20 ? pg[0] : null };
  };
  const base = live([]);
  const page = boot({ fixtures: false, wide: true, hash: "#dm/coordinator", fetch: async (u, o) => {
    const m = /direct\/coordinator(?:\?before=(\d+))?$/.exec(u);
    return m ? { ok: true, status: 200, text: async () => JSON.stringify(pageOf(m[1])) } : base(u, o);
  } });
  await settle();
  const first = page.run(`data["direct/coordinator"].next_before`);
  await page.click({ dataset: { chatOlder: String(first) } });
  const shownIds = () => new Set(page.run(`chatTopics(data["direct/coordinator"]).concat(data["direct/coordinator"].topics).map(t => t.id)`));
  assert.equal(shownIds().size, 30);
  ids = [...ids, 31];   // a thread starts: the newest page now begins one higher
  await page.run("refresh()"); await settle();
  assert.deepEqual([...shownIds()].sort((a, b) => a - b), ids);
});

test("Direct: an older thread read or replied to elsewhere is refreshed by the next poll, with no new thread", async () => {
  const mk = (id, extra = {}) => ({ ...fixture("direct/coordinator.json").topics[0], id, title: `thread ${id}`, unread: false, ...extra });
  let unreadOlder = true;
  const pageOf = before => before
    ? { role: "coordinator", topics: [mk(5, { unread: unreadOlder }), mk(6)], next_before: null }
    : { role: "coordinator", topics: [mk(90), mk(91)], next_before: 7 };
  const base = live([]);
  const page = boot({ fixtures: false, wide: true, hash: "#dm/coordinator", fetch: async (u, o) => {
    const m = /direct\/coordinator(?:\?before=(\d+))?$/.exec(u);
    return m ? { ok: true, status: 200, text: async () => JSON.stringify(pageOf(m[1])) } : base(u, o);
  } });
  await settle();
  await page.click({ dataset: { chatOlder: "7" } });
  assert.match(page.el("#chat-posts").innerHTML, /class="t e unread"[^>]*data-id="5"/);
  unreadOlder = false;   // read on another device: the newest page's cursor does not move
  await page.run("refresh()"); await settle();
  assert.doesNotMatch(page.el("#chat-posts").innerHTML, /class="t e unread"[^>]*data-id="5"/);
  assert.match(page.el("#chat-posts").innerHTML, /data-id="5"/);
});

test("a question not put to the owner is not an owner card, and is labelled with who it was put to", async () => {
  const page = await at("#needs/topic/10");
  assert.equal(page.run(`openQuestion(data["topics/10"]).id`), 18);
  page.run(`data["topics/10"].posts.find(p => p.id === 18).to = "flywheel"`);
  assert.equal(page.run(`openQuestion(data["topics/10"])`), null);
  const html = page.run(`questionHtml(data["topics/10"].posts.find(p => p.id === 18), data["topics/10"], threadCtx(data["topics/10"]))`);
  assert.match(html, /<div class="qlabel">Asked flywheel<\/div>/);
  assert.match(html, /<section class="question" /, "no yellow edge: the owner does not owe it");
});

test("Direct with an open thread and no standing topic replies in the newest open thread", async () => {
  const posts = [];
  const page = await liveAt("#dm/coordinator", posts);
  assert.match(page.el("#chat-posts").innerHTML, /data-open="topic" data-id="90"/);
  page.run(`data["direct/coordinator"].standing = null`);
  box(page, "dm.coordinator", "hello");
  await page.click({ dataset: { send: "dm.coordinator" }, disabled: false });
  assert.deepEqual(posts.pop(), ["api/topics/90/reply", { text: "hello", reply_to: null, tags: [], cc: [] }, false]);
  // Of several open threads, the one started last; a closed thread started later is passed over.
  page.run(`const t0 = data["direct/coordinator"].topics[0]; data["direct/coordinator"] = { ...data["direct/coordinator"], topics: [{ ...t0, id: 120, state: "closed" }, { ...t0, id: 95 }, t0] }`);
  box(page, "dm.coordinator", "again");
  await page.click({ dataset: { send: "dm.coordinator" }, disabled: false });
  assert.deepEqual(posts.pop(), ["api/topics/95/reply", { text: "again", reply_to: null, tags: [], cc: [] }, false]);
});

test("Direct with no open thread starts a note with the role", async () => {
  const posts = [];
  const page = await liveAt("#dm/coordinator", posts);
  page.run(`data["direct/coordinator"] = { ...data["direct/coordinator"], standing: null, topics: data["direct/coordinator"].topics.map(t => ({ ...t, state: "closed" })) }`);
  box(page, "dm.coordinator", "hello");
  await page.click({ dataset: { send: "dm.coordinator" }, disabled: false });
  assert.deepEqual(posts.pop(), ["api/topics", { text: "hello", work: null, to: "coordinator", tags: [], cc: [], continues: null }, false]);
});

test("a Direct poll redraws the rows and leaves the composer alone", async () => {
  const page = await liveAt("#dm/coordinator", []);
  const writes = countWrites(page.el("#thread"));
  page.run(`data["direct/coordinator"] = { ...data["direct/coordinator"], topics: data["direct/coordinator"].topics.concat([{ ...data["direct/coordinator"].topics[0], id: 99, title: "Newest", root_text: "Newest" }]) }; renderPane()`);
  assert.equal(writes(), 0);
  assert.match(page.el("#chat-posts").innerHTML, /Newest/);
});

test("Direct with only closed threads on its newest page replies in an open thread on an older page, loaded or not", async () => {
  const posts = [], base = live(posts), t0 = fixture("direct/coordinator.json").topics[0];
  const reply = body => ({ ok: true, status: 200, text: async () => JSON.stringify(body) });
  const mk = (id, state) => ({ ...t0, id, state });
  const mount = () => boot({ fixtures: false, wide: true, hash: "#dm/coordinator", fetch: async (u, o) =>
    /direct\/coordinator\?before=90$/.test(u) ? reply({ role: "coordinator", topics: [mk(40, "closed"), mk(41, "open")], next_before: 30 })
      : /direct\/coordinator\?before=30$/.test(u) ? reply({ role: "coordinator", topics: [mk(10, "open")], next_before: null })
      : /direct\/coordinator$/.test(u) ? reply({ role: "coordinator", topics: [mk(95, "closed"), mk(96, "closed")], next_before: 90 }) : base(u, o) });
  let page = mount(); await settle();
  box(page, "dm.coordinator", "hello");
  await page.click({ dataset: { send: "dm.coordinator" }, disabled: false });
  assert.equal(posts.pop()[0], "api/topics/41/reply", "an older page not loaded");
  page = mount(); await settle();
  await page.click({ dataset: { chatOlder: "90" } });
  page.run(`chatOlder.topics = chatOlder.topics.map(t => ({ ...t, state: "open" }))`);
  box(page, "dm.coordinator", "again");
  await page.click({ dataset: { send: "dm.coordinator" }, disabled: false });
  assert.equal(posts.pop()[0], "api/topics/41/reply", "an older page loaded");
});

test("Direct shows Show older when a page has next_before, and prepends what it fetches", async () => {
  const base = live([]), old = { ...fixture("direct/coordinator.json").topics[0], id: 40, title: "from long ago", root_text: "from long ago", state: "closed" };
  const reply = body => ({ ok: true, status: 200, text: async () => JSON.stringify(body) });
  const page = boot({ fixtures: false, wide: true, hash: "#dm/coordinator", fetch: async (u, o) =>
    /direct\/coordinator\?before=90$/.test(u) ? reply({ role: "coordinator", topics: [old], next_before: null })
      : /direct\/coordinator$/.test(u) ? reply({ ...fixture("direct/coordinator.json"), next_before: 90 }) : base(u, o) });
  await settle();
  assert.match(page.el("#thread").innerHTML, /data-chat-older="90"/);
  await page.click({ dataset: { chatOlder: "90" } });
  assert.match(page.el("#chat-posts").innerHTML, /from long ago/);
  assert.doesNotMatch(page.el("#chat-posts").innerHTML, /data-chat-older/);
});

test("a poll leaves the New piece of work form as typed", async () => {
  const page = await liveAt("#needs/new/work", []);
  const writes = countWrites(page.el("#thread"));
  page.run(`data.nav = { ...data.nav, needs_you: 9 }; renderOpen(false)`);
  assert.equal(writes(), 0);
});

test("finishing a send clears only the composer it came from", async () => {
  let release;
  const gate = new Promise(r => { release = r; });
  const base = live([]);
  const page = boot({ fixtures: false, wide: true, hash: "#needs/topic/10", fetch: async (u, o) => o && o.method === "POST" ? gate : base(u, o) });
  await settle();
  typeIn(page, boxNow(page, 10), "@");
  await page.click({ dataset: { tag: "design" } });
  typeIn(page, page.el("#reply-text"), "first");
  const sending = page.click({ dataset: { send: "10" }, disabled: false });
  await tick();
  page.go("needs/topic/30"); await settle();
  typeIn(page, boxNow(page, 30), "@");
  await page.click({ dataset: { tag: "flywheel" } });
  await page.click({ dataset: { sel: "32" } });
  release({ ok: true, status: 200, json: async () => ({ ok: true }) });
  await sending;
  assert.equal(page.run(`JSON.stringify(namesOf(boxOf("30")).tags)`), '["flywheel"]');
  assert.equal(page.run("state.sel"), 32);
});

test("the switch and other controls with no border keep the focus outline", () => {
  const css = fs.readFileSync(path.join(__dirname, "app.css"), "utf8");
  const rule = css.split("\n").find(l => /:focus\s*\{[^}]*outline: none/.test(l));
  assert.ok(rule, "a field focus rule exists");
  assert.doesNotMatch(rule, /(^|,\s*)input:focus/);
  assert.match(rule, /checkbox/);
});

/* The data-part sections of a ticket page, in the order of the parsed tree (the page's own parser, below): the kids of the
   page's .screen, or of the root when the markup is ticketView's own. */
const sectionsOf = html => { const r = parseHtml(html), s = r.kids.find(n => n.attrs.class === "screen"); return (s || r).kids.filter(n => n.attrs["data-part"]); };
const parts = html => sectionsOf(html).map(n => n.attrs["data-part"]);

test("a ticket page leads with its problem and outcome and ends with its steps, closed unless parked", async () => {
  const page = boot({ fixtures: true, fetch: down, wide: true });
  await tick();
  /* Through renderOpen, the path the app takes: what the test reads is what was mounted in the thread column. */
  const view = (t, open, closed) => {
    const id = JSON.stringify(t.id);
    page.el("#thread").innerHTML = "";
    page.run(`state.open = { kind: "t", id: ${id} };
      data["tickets/" + ${id}] = ${JSON.stringify(t)};
      data["topics?state=open&ticket=" + ${id}] = ${JSON.stringify(open)};
      data["topics?state=closed&ticket=" + ${id}] = ${JSON.stringify(closed)};
      renderOpen(true)`);
    return page.el("#thread").innerHTML;
  };
  const before = (html, ...marks) => marks.slice(1).forEach((m, i) => assert.ok(html.indexOf(marks[i]) >= 0 && html.indexOf(marks[i]) < html.indexOf(m), `${marks[i]} before ${m}`));
  const t44 = fixture("tickets/t-44.json");
  const html = view(t44, { topics: [] }, { topics: closedTopics(1, { ticket: "t-44" }), next_before: null });
  assert.deepEqual(parts(html), ["problem", "after", "done-when", "review", "decisions", "sessions", "topics", "steps"]);
  assert.match(html, /<details class="card" data-part="steps"><summary>/);   // in flight: closed
  const spent = view({ ...t44, spend: fixture("tickets/t-33.json").spend }, { topics: [] }, { topics: [], next_before: null });
  assert.deepEqual(parts(spent), ["problem", "after", "done-when", "review", "spend", "decisions", "sessions", "steps"]);   // Spend, when a job gave any, after Review
  before(html, `class="qtitle">${page.run(`esc(${JSON.stringify(t44.title)})`)}<`, `class="pos`, 'data-part="problem"');   // title, then position, then Problem
  const t49 = fixture("tickets/t-49.json");
  const parked = view(t49, { topics: [] }, { topics: [], next_before: null });
  assert.deepEqual(parts(parked), ["intro", "review", "decisions", "sessions", "steps"]);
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

test("the ticket page drawn into the thread column has its sections in order, and Steps open only while parked", async () => {
  const sections = async id => {
    const page = await at(`#needs/t/${id}`);
    const parts = sectionsOf(page.el("#thread").innerHTML);
    return { order: parts.map(n => n.attrs["data-part"]), steps: parts.find(n => n.attrs["data-part"] === "steps") };
  };
  const flight = await sections("t-44");
  assert.deepEqual(flight.order, ["problem", "after", "done-when", "review", "decisions", "sessions", "steps"]);
  assert.equal(flight.steps.tag, "details");
  assert.equal("open" in flight.steps.attrs, false);
  const parked = await sections("t-49");
  assert.deepEqual(parked.order, ["intro", "review", "decisions", "sessions", "topics", "steps"]);
  assert.equal(parked.steps.tag, "details");
  assert.equal("open" in parked.steps.attrs, true);
});

test("a ticket with no topic shows no Threads section", async () => {
  const page = boot({ fixtures: true, fetch: down });
  await tick();
  page.run(`state.open = { kind: "t", id: "t-41" }`);
  const html = page.run(`ticketView(${JSON.stringify(fixture("tickets/t-41.json"))}, [{ topics: [] }, { topics: [], next_before: null }])`);
  assert.doesNotMatch(html, /data-part="topics"|Threads</);
});

test("a ticket without Problem or After this shows its intro, or says it does not say what it is for", async () => {
  const page = boot({ fixtures: true, fetch: down });
  await tick();
  page.run(`state.open = { kind: "t", id: "t-56" }`);
  const view = t => page.run(`ticketView(${JSON.stringify(t)}, [{ topics: [] }, { topics: [], next_before: null }])`);
  const t56 = fixture("tickets/t-56.json");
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
  page.run(`state.open = { kind: "t", id: "t-44" }`);
  const html = page.run(`ticketView(${JSON.stringify(fixture("tickets/t-44.json"))}, [{ topics: [] }, { topics: [], next_before: null }])`);
  const [live, hidden] = html.split('<details class="replaced">');
  assert.match(live, /<div class="dtext md"><p>Replay sends events oldest first, one batch per 500 events\.<\/p>\s*<\/div>\s*<div class="meta">flywheel, ratified by switchyard, /);
  assert.match(live, /D-44-3/);
  assert.doesNotMatch(live, /one batch per 200 events/);
  assert.match(hidden, /<summary>Show replaced \(1\)<\/summary>[\s\S]*one batch per 200 events[\s\S]*replaced by D-44-3/);
});

test("a ticket with a pr_url links Changes to the pull request's files view; one without has no Changes", async () => {
  const page = boot({ fixtures: true, fetch: down });
  await tick();
  page.run(`state.open = { kind: "t", id: "t-44" }`);
  const view = t => page.run(`ticketView(${JSON.stringify(t)}, [{ topics: [] }, { topics: [], next_before: null }])`);
  const t44 = fixture("tickets/t-44.json");
  assert.match(view(t44), /<a href="https:\/\/github\.com\/example\/yard\/pull\/49\/files" target="_blank" rel="noopener noreferrer" data-ext="the changes in PR #49">Changes<\/a>/);
  assert.match(view({ ...t44, pr_url: "https://github.com/example/yard/pull/49/" }), /href="https:\/\/github\.com\/example\/yard\/pull\/49\/files"/);
  assert.doesNotMatch(view({ ...t44, pr: null, pr_url: null }), />Changes</);
  assert.doesNotMatch(view({ ...t44, pr_url: "javascript:alert(1)" }), />Changes</);
});

/* Activity has no screen since Console 18; GET /api/activity stays served, and its fixtures follow the quieter feed. */
test("System spans both right columns as a set of cards; the activity fixture has no CI rows and ?all=1 has them", async () => {
  const page = await at("#system");
  assert.equal(page.el("#app").dataset.view, "pane");
  assert.match(page.el("#thread").innerHTML, /^<div class="screen">(<p class="held">([^<]|<a [^>]*>[^<]*<\/a>)*<\/p>)*<h2>System<\/h2>(<p class="lede">[^<]*<\/p>)?<div class="sysgrid">/);
  const act = fixture("activity.json"), all = fixture("activity-all.json");
  assert.ok(!act.items.some(a => a.kind === "ci"));
  assert.ok(act.items.some(a => a.kind === "main"));
  assert.ok(all.items.some(a => a.kind === "ci"));
});

test("System lists each passkey with its kind in words and offers another", () => {
  const page = boot({ fixtures: true, fetch: down });
  const system = JSON.parse(fs.readFileSync(path.join(__dirname, "fixtures", "system.json"), "utf8"));
  system.passkeys.push({ label: "old", kind: "unknown", created_at: 1, last_used_at: null });
  const html = page.run(`systemHtml(${JSON.stringify(system)})`);
  for (const words of ["Built into this kind of device", "Separate key or another device", "Not recorded"]) assert.ok(html.includes(words), words);
  assert.match(html, /<a class="btn" href="enrol">Add another passkey<\/a>/);
  const one = page.run(`systemHtml(${JSON.stringify({ ...system, passkeys: [system.passkeys[0]] })})`);
  assert.match(one, /<a class="btn" href="enrol">Add another passkey<\/a>/);
  const none = page.run(`systemHtml(${JSON.stringify({ ...system, passkeys: [] })})`);
  assert.ok(!none.includes("Add another passkey"));
  assert.match(none, /yard owner enroll/);
});

test("the origin notice shows only on a loopback page whose origin is another host", async () => {
  const notice = { hidden: true, textContent: "", children: [], append(c) { this.children.push(c); } };
  const run = (href, origin) => {
    const ctx = vm.createContext({
      URL, location: { href },
      document: { querySelector: () => notice, createElement: () => ({}) },
      fetch: async () => ({ ok: true, json: async () => ({ origin }) })
    });
    vm.runInContext(fs.readFileSync(path.join(__dirname, "origin.js"), "utf8"), ctx);
    return ctx;
  };
  const ctx = run("http://localhost:7878/", "https://box.tail.ts.net");
  const where = (href, origin) => vm.runInContext(`elsewhere(${JSON.stringify(href)}, ${JSON.stringify(origin)})`, ctx);
  assert.equal(where("http://localhost:7878/enrol", "https://box.tail.ts.net"), "https://box.tail.ts.net/enrol");
  assert.equal(where("http://127.0.0.1:7878/#system", "https://box.tail.ts.net"), "https://box.tail.ts.net/#system");
  assert.equal(where("http://[::1]:7878/", "https://box.tail.ts.net"), "https://box.tail.ts.net/");
  assert.equal(where("http://localhost:7878/", "http://localhost:7878"), null);
  assert.equal(where("http://localhost:7878/", null), null);
  assert.equal(where("https://box.tail.ts.net/", "https://box.tail.ts.net"), null);
  await tick();
  assert.equal(notice.hidden, false);
  assert.match(notice.textContent, /Passkeys work only at Yard's own address/);
  assert.equal(notice.children[0].href, "https://box.tail.ts.net/");
  assert.equal(notice.children[0].textContent, "https://box.tail.ts.net");
});

test("the sign-in link follows the page as it is now, and a failed origin read is tried again", async () => {
  const location = { href: "http://localhost:7878/#needs" };
  let fail = true;
  const ctx = vm.createContext({
    URL, location, setTimeout: () => {},
    document: { querySelector: () => ({ append() {} }), createElement: () => ({}) },
    fetch: async () => { if (fail) throw new Error("offline"); return { ok: true, json: async () => ({ origin: "https://box.tail.ts.net" }) }; }
  });
  vm.runInContext(fs.readFileSync(path.join(__dirname, "origin.js"), "utf8"), ctx);
  assert.equal(await vm.runInContext("originTarget()", ctx), null);   // offline at load
  fail = false;
  location.href = "http://localhost:7878/#needs/topic/7";             // the owner opened a topic since
  assert.equal(await vm.runInContext("originTarget()", ctx), "https://box.tail.ts.net/#needs/topic/7");
  location.href = "http://localhost:7878/#system";
  assert.equal(await vm.runInContext("originTarget()", ctx), "https://box.tail.ts.net/#system");
});

test("the origin notice appears once a read that failed for longer than a minute succeeds", async () => {
  const notice = { hidden: true, textContent: "", children: [], append(c) { this.children.push(c); } };
  const timers = [];
  let fails = 12;
  const ctx = vm.createContext({
    URL, location: { href: "http://localhost:7878/" }, setTimeout: (f, ms) => timers.push([f, ms]),
    document: { querySelector: () => notice, createElement: () => ({}) },
    fetch: async () => { if (fails-- > 0) throw new Error("offline"); return { ok: true, json: async () => ({ origin: "https://box.tail.ts.net" }) }; }
  });
  vm.runInContext(fs.readFileSync(path.join(__dirname, "origin.js"), "utf8"), ctx);
  for (let i = 0; i < 12; i++) { await tick(); assert.equal(notice.hidden, true); const [f] = timers.shift(); f(); }
  await tick();
  assert.equal(notice.hidden, false);
  assert.equal(notice.children[0].href, "https://box.tail.ts.net/");
  assert.equal(timers.length, 0);
});

test("a sign-in read that overlaps the initial origin read cannot hide the notice", async () => {
  const notice = { hidden: true, textContent: "", children: [], append(c) { this.children.push(c); } };
  const timers = [], calls = [];
  const ctx = vm.createContext({
    URL, location: { href: "http://localhost:7878/" }, setTimeout: (f, ms) => timers.push([f, ms]),
    document: { querySelector: () => notice, createElement: () => ({}) },
    fetch: () => new Promise((resolve, reject) => calls.push({ resolve, reject }))
  });
  vm.runInContext(fs.readFileSync(path.join(__dirname, "origin.js"), "utf8"), ctx);   // initial read pending
  const signIn = vm.runInContext("originTarget()", ctx);                                // sign-in starts another
  const ok = { ok: true, json: async () => ({ origin: "https://box.tail.ts.net" }) };
  if (calls.length > 1) { calls[1].resolve(ok); assert.equal(await signIn, "https://box.tail.ts.net/"); calls[0].reject(new Error("late failure")); }
  else { calls[0].resolve(ok); assert.equal(await signIn, "https://box.tail.ts.net/"); }
  await tick(); await tick();
  assert.equal(notice.hidden, false);
});

test("Escape with the sign-in dialog open leaves the open thread alone", async () => {
  const page = await at("#needs/topic/10");
  assert.ok(page.run("state.open"));
  page.el("#signin").open = true;
  page.key("Escape");
  page.key("g"); page.key("s");
  assert.equal(page.ctx.location.hash, "#needs/topic/10", "the thread is still open");
  page.el("#signin").open = false;
  page.key("Escape");
  assert.equal(page.ctx.location.hash, "inbox");
});

/* A live yardd that also takes the picture writes, recording each as [method, Content-Type, body]. */
function livePictures(writes, reply = () => ({ status: 200, j: { ok: true, text: "done" } })) {
  const base = live([]);
  return async (url, opt) => {
    if (/api\/picture$/.test(String(url))) {
      writes.push([opt.method, opt.headers["Content-Type"], opt.body]);
      const { status, j } = reply();
      return { ok: status === 200, status, json: async () => j };
    }
    return base(url, opt);
  };
}

test("pictures at 390px: drawn over the mark wherever a mark is, from nav's hash; a picture that fails leaves the mark", async () => {
  const page = boot({ fixtures: false, fetch: live([]), hash: "#w/fiber-cutover/topic/30", wide: false });
  await settle();
  const file = JSON.parse(fs.readFileSync(path.join(__dirname, "marks.json"), "utf8"));
  assert.doesNotMatch(page.run(`mark("flywheel")`), /<img/, "no picture without a hash");
  page.run(`data.nav.roles.flywheel.picture = "abc"; data.nav.owner.picture = "def"; renderOpen(true)`);
  const fly = page.run(`mark("flywheel")`);
  assert.match(fly, /<img class="pic" src="api\/pictures\/flywheel\?v=abc" alt="" decoding="async">/);
  assert.ok(fly.includes(file.glyphs.find(g => g.name === "crown").path), "the mark is still drawn under it");
  assert.match(page.run(`mark("owner", true)`), /class="mark sm glyph fixed"[^]*src="api\/pictures\/owner\?v=def"/);
  assert.doesNotMatch(page.run(`mark("yardd")`), /<img/);
  // A thread's posts draw theirs through mark() too.
  assert.match(page.el("#thread").innerHTML, /<span class="mark[^"]*" data-role="flywheel"[^>]*>[^]*?<img class="pic" src="api\/pictures\/flywheel\?v=abc"/);
  // Load hides the mark under it; an error drops the picture and the mark shows again, and is not asked for again.
  const parent = { cls: new Set(["mark"]), classList: { add(c) { parent.cls.add(c); }, remove(c) { parent.cls.delete(c); } } };
  const img = { removed: false, parentNode: parent, classList: { contains: c => c === "pic" }, getAttribute: () => "api/pictures/flywheel?v=abc", remove() { this.removed = true; } };
  page.fire("load", { target: img });
  assert.ok(parent.cls.has("pic-on"));
  page.fire("error", { target: img });
  assert.ok(img.removed && !parent.cls.has("pic-on"));
  assert.doesNotMatch(page.run(`mark("flywheel")`), /<img/);
  page.run(`data.nav.roles.flywheel.picture = "new"`);
  assert.match(page.run(`mark("flywheel")`), /v=new/, "a new hash is asked for");
  const css = fs.readFileSync(path.join(__dirname, "app.css"), "utf8");
  assert.match(css, /\.mark \.pic \{[^}]*object-fit: cover; object-position: center; border-radius: 50%;/);
});

test("the owner's picture sheet at 390px sets a picture from a file as its bytes and clears it; a refusal keeps the sheet", async () => {
  const writes = [];
  let answer = { status: 200, j: { ok: true, text: "Your picture is set" } };
  const page = boot({ fixtures: false, fetch: livePictures(writes, () => answer), hash: "#system", wide: false });
  await settle();
  assert.match(page.el("#thread").innerHTML, /<h3>Your picture<\/h3>[^]*None: your mark is shown[^]*data-picture="sheet"/);
  await page.click({ dataset: { picture: "sheet" } });
  assert.equal(page.el("#sheet").open, true);
  const sheet = page.el("#sheet-body").innerHTML;
  assert.match(sheet, /<label for="pic-file">Picture<\/label><input type="file" id="pic-file" accept="image\/png,image\/jpeg,image\/webp,image\/heic,image\/heif">/);
  assert.doesNotMatch(sheet, /data-picture="clear"/, "nothing to remove");
  page.el("#pic-file").files = [];
  await page.click({ dataset: { picture: "set" } });
  assert.match(page.el("#toast").textContent, /Pick a picture first/);
  assert.equal(writes.length, 0);
  const face = { name: "face.png", type: "image/png" };
  page.el("#pic-file").files = [face];
  answer = { status: 400, j: { ok: false, error: "type", detail: "an SVG or other markup is refused" } };
  await page.click({ dataset: { picture: "set" } });
  assert.match(page.el("#toast").textContent, /Not sent: an SVG or other markup is refused/);
  assert.equal(page.el("#sheet").open, true, "a refusal keeps the sheet");
  answer = { status: 200, j: { ok: true, text: "Your picture is set" } };
  await page.click({ dataset: { picture: "set" } });
  assert.deepEqual(writes[1], ["POST", "application/octet-stream", face], "the file as it is, as bytes");
  assert.equal(page.el("#sheet").open, false);
  page.run(`data.nav.owner.picture = "h1"`);
  await page.click({ dataset: { picture: "sheet" } });
  assert.match(page.el("#sheet-body").innerHTML, /src="api\/pictures\/owner\?v=h1"[^]*data-picture="clear"/);
  answer = { status: 200, j: { ok: true, text: "Your picture is cleared" } };
  await page.click({ dataset: { picture: "clear" } });
  assert.deepEqual(writes[2], ["DELETE", undefined, undefined]);
  assert.equal(page.el("#sheet").open, false);
  assert.match(page.el("#toast").textContent, /Your picture is cleared/);
});

/* A browser's decoder and canvas, stubbed (t-367). A file is { w, h, size, type, orient }: `orient` 6 is a phone photo
   stored on its side, which the decoder stands up only when asked for "from-image". `size(type, q, w, h)` is what the
   canvas's encoder gives; `webp: false` is a browser that gives its PNG when asked for WebP. Records each draw and encode. */
function pictureBrowser({ size = () => 100 * 1024, webp = true, gate = null, noContext = false, fails = () => false } = {}) {
  const log = { opts: [], encodes: [], draws: [], fills: 0, closed: 0 };
  const globals = { createImageBitmap: async (f, opt) => {
    log.opts.push(opt);
    if (gate) await gate;
    if (f.unreadable) throw new Error("The source image could not be decoded.");
    const turn = f.orient === 6 && opt && opt.imageOrientation === "from-image";
    return { width: turn ? f.h : f.w, height: turn ? f.w : f.h, close() { log.closed++; } };
  } };
  const createElement = tag => {
    assert.equal(tag, "canvas");
    const canvas = { width: 0, height: 0,
      getContext: () => (noContext ? null : { fillRect() { log.fills++; }, drawImage: (b, x, y, w, h) => log.draws.push([w, h]) }),
      toBlob(cb, type, q) {
        const got = type === "image/webp" && !webp ? "image/png" : type;
        log.encodes.push([got, q, canvas.width, canvas.height]);
        if (fails(got, q)) { setTimeout(() => cb(null), 0); return; }
        setTimeout(() => cb({ type: got, size: size(got, q, canvas.width, canvas.height), w: canvas.width, h: canvas.height }), 0);
      } };
    return canvas;
  };
  return { log, globals, createElement };
}
/* A picked file as the stub decoder reads it, with the leading bytes of its real format (or none). */
const MAGIC = { png: [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a], jpeg: [0xff, 0xd8, 0xff, 0xe0], webp: [..."RIFF"].map(c => c.charCodeAt(0)).concat([0, 0, 0, 0], [..."WEBP"].map(c => c.charCodeAt(0))), heic: [0, 0, 0, 0x18, 0x66, 0x74, 0x79, 0x70, 0x68, 0x65, 0x69, 0x63] };
const picked = (kind, props) => ({ ...props, slice: (a, b) => ({ arrayBuffer: async () => new Uint8Array(MAGIC[kind] || []).slice(a, b).buffer }) });
async function pickPicture(b, file, answer = () => ({ status: 200, j: { ok: true, text: "Your picture is set" } })) {
  const writes = [];
  const page = boot({ fixtures: false, fetch: livePictures(writes, answer), hash: "#system", wide: false, globals: b.globals, createElement: b.createElement });
  await settle();
  await page.click({ dataset: { picture: "sheet" } });
  page.el("#pic-file").files = [file];
  await page.click({ dataset: { picture: "set" } });
  return { page, writes };
}
const KB = 1024;

test("the picture sheet says large photos are made smaller and takes HEIC and HEIF", async () => {
  const page = boot({ fixtures: false, fetch: livePictures([]), hash: "#system", wide: false });
  await settle();
  await page.click({ dataset: { picture: "sheet" } });
  const sheet = page.el("#sheet-body").innerHTML;
  assert.match(sheet, /Large photos are made smaller to fit\./);
  assert.match(sheet, /accept="image\/png,image\/jpeg,image\/webp,image\/heic,image\/heif"/);
});

test("a 4000×3000 phone photo is sent as a 1024×768 WebP under 512 KB, the right way up", async () => {
  const b = pictureBrowser();
  const photo = picked("jpeg", { name: "IMG.jpg", type: "image/jpeg", w: 4000, h: 3000, size: 4 * 1024 * KB });
  const { page, writes } = await pickPicture(b, photo);
  assert.equal(writes.length, 1);
  const [method, ct, body] = writes[0];
  assert.equal(method, "POST"); assert.equal(ct, "application/octet-stream");
  assert.deepEqual([body.type, body.w, body.h], ["image/webp", 1024, 768]);
  assert.ok(body.size <= 512 * KB);
  assert.deepEqual(b.log.encodes, [["image/webp", 0.85, 1024, 768]], "the first quality that fits is kept");
  assert.deepEqual(JSON.parse(JSON.stringify(b.log.opts)), [{ imageOrientation: "from-image" }]);
  assert.equal(b.log.closed, 1, "the decoded bitmap is let go");
  assert.equal(page.el("#sheet").open, false);
  // Stored on its side, as a phone keeps a portrait photo: it stands up, 768×1024.
  const b2 = pictureBrowser();
  const { writes: w2 } = await pickPicture(b2, picked("jpeg", { ...photo, orient: 6 }));
  assert.deepEqual([w2[0][2].w, w2[0][2].h], [768, 1024]);
  assert.deepEqual(b2.log.draws, [[768, 1024]]);
});

test("a picture within every limit is sent byte for byte; one under 64 pixels a side is refused", async () => {
  const b = pictureBrowser();
  const small = picked("png", { name: "face.png", type: "image/png", w: 256, h: 256, size: 40 * KB });
  const { writes } = await pickPicture(b, small);
  assert.equal(writes[0][2], small, "the file itself, not a copy");
  assert.equal(b.log.encodes.length, 0);
  for (const f of [picked("webp", { name: "1024.webp", type: "image/webp", w: 1024, h: 64, size: 512 * KB }), picked("jpeg", { name: "a.jpg", type: "image/jpeg", w: 64, h: 1024, size: 10 * KB }), picked("png", { name: "unlabelled", type: "", w: 300, h: 200, size: 50 * KB })]) {
    const { writes: w } = await pickPicture(pictureBrowser(), f);
    assert.equal(w[0][2], f, `${f.name} is at the limits and is sent as it is`);
  }
  for (const f of [picked("png", { name: "tiny.png", type: "image/png", w: 63, h: 200, size: KB }), picked("jpeg", { name: "strip.jpg", type: "image/jpeg", w: 4000, h: 200, size: 2 * 1024 * KB })]) {
    const t = pictureBrowser();
    const { page, writes: w } = await pickPicture(t, f);
    assert.equal(w.length, 0, `${f.name} is not sent`);
    assert.match(page.el("#toast").textContent, /Not sent: A picture must be 64 to 1024 pixels a side/);
    assert.equal(page.el("#sheet").open, true);
    assert.equal(t.log.encodes.length, 0);
  }
});

test("a picture's quality steps down from 0.85 to 0.5 until it fits, with JPEG where the browser has no WebP", async () => {
  // Big at every quality above 0.6: the first under 512 KB is sent.
  const b = pictureBrowser({ size: (t, q) => (q > 0.6 ? 600 : 300) * KB });
  const { writes } = await pickPicture(b, picked("png", { name: "big.png", type: "image/png", w: 900, h: 900, size: 2 * 1024 * KB }));
  const qs = b.log.encodes.map(e => e[1]);
  assert.deepEqual(qs, [0.85, 0.75, 0.65, 0.55]);
  assert.ok(qs.every((q, i) => i === 0 || q < qs[i - 1]));
  assert.deepEqual([writes[0][2].type, writes[0][2].w, writes[0][2].size], ["image/webp", 900, 300 * KB], "within the sides: not scaled, only encoded");
  // No WebP encoder: JPEG, over white, at the same qualities.
  const j = pictureBrowser({ webp: false, size: (t, q) => (t === "image/png" ? 900 : q > 0.8 ? 520 : 500) * KB });
  const { writes: wj } = await pickPicture(j, picked("heic", { name: "IMG.heic", type: "image/heic", w: 3024, h: 4032, size: 2 * 1024 * KB }));
  assert.deepEqual(j.log.encodes.map(e => e.slice(0, 2)), [["image/png", 0.85], ["image/jpeg", 0.85], ["image/jpeg", 0.75]]);
  assert.deepEqual([wj[0][2].type, wj[0][2].w, wj[0][2].h], ["image/jpeg", 768, 1024]);
  assert.equal(j.log.fills, 1);
});

test("a picture still over 512 KB at quality 0.5 is refused and nothing is sent; one the browser cannot read is refused", async () => {
  const b = pictureBrowser({ size: () => 513 * KB });
  const { page, writes } = await pickPicture(b, picked("png", { name: "noise.png", type: "image/png", w: 3000, h: 3000, size: 9 * 1024 * KB }));
  assert.equal(writes.length, 0);
  assert.deepEqual(b.log.encodes.map(e => e[1]), [0.85, 0.75, 0.65, 0.55, 0.5]);
  assert.match(page.el("#toast").textContent, /Not sent: this picture is still over 512 KB once made smaller/);
  assert.equal(page.el("#sheet").open, true);
  const u = pictureBrowser();
  const { page: p2, writes: w2 } = await pickPicture(u, picked("heic", { name: "IMG.heic", type: "image/heic", unreadable: true, size: 2 * 1024 * KB }));
  assert.equal(w2.length, 0);
  assert.equal(p2.el("#toast").textContent, "This picture's format can't be read here; try a JPEG or PNG.");
});

test("a picture's format is read from its bytes: a small HEIC labelled JPEG is re-encoded, not sent as it is", async () => {
  const b = pictureBrowser();
  const heic = picked("heic", { name: "IMG.jpg", type: "image/jpeg", w: 800, h: 600, size: 200 * KB });
  const { writes } = await pickPicture(b, heic);
  assert.notEqual(writes[0][2], heic);
  assert.deepEqual([writes[0][2].type, writes[0][2].w, writes[0][2].h], ["image/webp", 800, 600]);
});

test("a canvas that cannot be had or cannot encode refuses with a reason, not a size", async () => {
  const big = () => picked("jpeg", { name: "IMG.jpg", type: "image/jpeg", w: 4000, h: 3000, size: 4 * 1024 * KB });
  const unmade = /Not sent: this browser couldn't make the picture smaller/;
  const n = pictureBrowser({ noContext: true });
  const { page, writes } = await pickPicture(n, big());
  assert.equal(writes.length, 0);
  assert.match(page.el("#toast").textContent, unmade);
  assert.equal(n.log.closed, 1);
  // WebP fails to encode: JPEG is tried instead, and sent.
  const w = pictureBrowser({ fails: t => t === "image/webp" });
  const { writes: ww } = await pickPicture(w, big());
  assert.deepEqual(w.log.encodes.map(e => e[0]), ["image/webp", "image/jpeg"]);
  assert.equal(ww[0][2].type, "image/jpeg");
  // Nothing encodes: one try of each, then the reason; no quality ladder, no claim about its size.
  const x = pictureBrowser({ fails: () => true });
  const { page: px, writes: wx } = await pickPicture(x, big());
  assert.equal(wx.length, 0);
  assert.deepEqual(x.log.encodes.map(e => e.slice(0, 2)), [["image/webp", 0.85], ["image/jpeg", 0.85]]);
  assert.match(px.el("#toast").textContent, unmade);
});

test("a fit the owner moved on from sends nothing; one picture write at a time", async () => {
  const big = () => picked("jpeg", { name: "IMG.jpg", type: "image/jpeg", w: 4000, h: 3000, size: 4 * 1024 * KB });
  const setUp = async () => {
    let open; const gate = new Promise(r => { open = r; });
    const b = pictureBrowser({ gate }), writes = [];
    const page = boot({ fixtures: false, fetch: livePictures(writes), hash: "#system", wide: false, globals: b.globals, createElement: b.createElement });
    await settle();
    await page.click({ dataset: { picture: "sheet" } });
    page.el("#pic-file").files = [big()];
    const pending = page.click({ dataset: { picture: "set" } });
    await tick();
    return { page, writes, open, pending };
  };
  // Cancelled while it was being fitted.
  let t = await setUp();
  t.page.el("#sheet").close();
  t.open(); await t.pending;
  assert.equal(t.writes.length, 0, "a cancelled sheet sends nothing");
  // Another file chosen.
  t = await setUp();
  t.page.el("#pic-file").files = [big()];
  t.open(); await t.pending;
  assert.equal(t.writes.length, 0, "a changed choice sends nothing");
  // The sheet opened again.
  t = await setUp();
  await t.page.click({ dataset: { picture: "sheet" } });
  t.open(); await t.pending;
  assert.equal(t.writes.length, 0, "a fit from an earlier sheet sends nothing");
  // Removed while it was being fitted: only the removal is sent.
  t = await setUp();
  await t.page.click({ dataset: { picture: "clear" } });
  t.open(); await t.pending;
  assert.deepEqual(t.writes.map(w => w[0]), ["DELETE"]);
  // A second write while one is being sent is refused.
  let answer; const held = new Promise(r => { answer = r; });
  const writes = [], base = livePictures(writes);
  const page = boot({ fixtures: false, hash: "#system", wide: false, fetch: async (url, opt) => {
    if (/api\/picture$/.test(String(url))) { await held; }
    return base(url, opt);
  } });
  await settle();
  await page.click({ dataset: { picture: "sheet" } });
  const first = page.click({ dataset: { picture: "clear" } });
  await tick();
  await page.click({ dataset: { picture: "clear" } });
  assert.match(page.el("#toast").textContent, /Your picture is still being sent/);
  answer(); await first;
  assert.equal(writes.length, 1);
});

test("a picture that failed for want of a session is asked for again after sign-in; More holds Your picture at 390px", async () => {
  let session = false;
  const base = live([]);
  const page = boot({ fixtures: false, hash: "#w/fiber-cutover/topic/30", wide: false, fetch: async (url, opt) => {
    const u = String(url);
    if (/auth\/login\/options$/.test(u)) return { ok: true, status: 200, json: async () => ({ publicKey: {} }) };
    if (/auth\/login$/.test(u)) { session = true; return { ok: true, status: 200, json: async () => ({ ok: true }) }; }
    if (/api\/picture$/.test(u)) return session ? { ok: true, status: 200, json: async () => ({ ok: true, text: "Your picture is set" }) } : { ok: false, status: 401, json: async () => ({ ok: false, error: "sign_in" }) };
    return base(url, opt);
  } });
  await settle();
  page.run(`data.nav.roles.flywheel.picture = "abc"; renderOpen(true)`);
  const parent = { classList: { add() {}, remove() {} } };
  page.fire("error", { target: { parentNode: parent, classList: { contains: c => c === "pic" }, getAttribute: () => "api/pictures/flywheel?v=abc", remove() {} } });
  assert.doesNotMatch(page.run(`mark("flywheel")`), /<img/, "the failed picture is not asked for");
  // More, the sheet of a thread at 390px, holds the owner's picture control; a write that needs the session signs in.
  await page.click({ dataset: { more: "30" } });
  assert.match(page.el("#sheet-body").innerHTML, /data-picture="sheet">Your picture<\/button>/);
  await page.click({ dataset: { picture: "sheet" } });
  page.el("#pic-file").files = [{ name: "a.png" }];
  await page.click({ dataset: { picture: "set" } });
  assert.equal(session, true);
  assert.match(page.run(`mark("flywheel")`), /v=abc/, "signing in lets the failed picture be asked for again");
});

test("a picture that failed while yardd was unreachable is asked for again when yardd answers", async () => {
  const page = boot({ fixtures: false, hash: "#w/fiber-cutover/topic/30", wide: false, fetch: live([]) });
  await settle();
  page.run(`data.nav.roles.flywheel.picture = "abc"; renderOpen(true); errors.nav = "network"; renderFoot()`);
  const parent = { classList: { add() {}, remove() {} } };
  page.fire("error", { target: { parentNode: parent, classList: { contains: c => c === "pic" }, getAttribute: () => "api/pictures/flywheel?v=abc", remove() {} } });
  assert.doesNotMatch(page.run(`mark("flywheel")`), /<img/, "the failed picture is not asked for");
  page.run(`delete errors.nav; renderFoot()`);
  assert.match(page.run(`mark("flywheel")`), /v=abc/, "yardd answering again lets it be asked for again");
});

test("a picture that failed is asked for again after the next successful refresh, with no poll failure between", async () => {
  const page = boot({ fixtures: false, hash: "#w/fiber-cutover/topic/30", wide: false, fetch: live([]) });
  await settle();
  page.run(`data.nav.roles.flywheel.picture = "abc"; renderOpen(true)`);
  const parent = { classList: { add() {}, remove() {} } };
  page.fire("error", { target: { parentNode: parent, classList: { contains: c => c === "pic" }, getAttribute: () => "api/pictures/flywheel?v=abc", remove() {} } });
  assert.doesNotMatch(page.run(`mark("flywheel")`), /<img/, "the failed picture is not asked for");
  assert.equal(page.run(`Object.keys(errors).length`), 0, "no poll failed");
  await page.run(`refresh()`);
  assert.match(page.run(`mark("flywheel")`), /v=abc/, "a successful refresh lets it be asked for again");
});

/* ---------- Settings (console-api.md Amendment 13, ticket 47) ---------- */
test("#settings opens Settings: five groups, then the foot with yardd's version and the console's address", async () => {
  for (const wide of [true, false]) {
    const page = await liveAt("#settings", [], undefined, { wide });
    assert.equal(page.el("#app").dataset.view, "pane", "Settings spans the list and thread columns");
    const html = page.el("#thread").innerHTML;
    const groups = [...html.matchAll(/<section class="sgroup"><h3>([^<]*)<\/h3>/g)].map(m => m[1]);
    assert.deepEqual(groups, ["This device and your others", "What you see", "How Yard runs", "The record", "Stopping things"]);
    // Each passkey by its label and when it was last used, then Add a device, the enrolment flow.
    assert.match(html, /href="#settings\/passkey\/2"><span class="title">laptop<\/span><span class="meta">Not used yet<\/span>/);
    assert.match(html, /href="#settings\/passkey\/1"><span class="title">phone<\/span><span class="meta">Used /);
    assert.match(html, /href="enrol"><span class="title">Add a device/);
    assert.match(html, /data-push="sheet"><span class="title">Notifications</, "Notifications opens its sheet");
    for (const row of ["hidden", "models", "limits", "files", "roles", "answers", "backups"]) assert.match(html, new RegExp(`href="#settings/${row}"`), row);
    assert.match(html, /data-picture="sheet"><span class="title">Your picture/);
    assert.match(html, /Files<\/span><span class="meta">240\.0 MB of 4768\.4 MB used/);
    // The stopping controls, the last two in red.
    assert.match(html, /class="srow" data-action="restart-role"><span class="title">Restart a role/);
    assert.match(html, /class="srow danger" data-action="stop-lane"><span class="title">Stop a lane/);
    assert.match(html, /class="srow danger" data-action="restart-workers"><span class="title">Restart the workers/);
    assert.ok(html.indexOf('data-action="restart-workers"') < html.indexOf('class="sfoot"'), "the foot is last");
    assert.match(html, /<footer class="sfoot"><p>yardd 0\.1\.0<\/p><p>https:\/\/yard\.example\/<\/p><\/footer>/);
    // The gear: at the top of home and at the foot of the left column; the stylesheet shows one for the width.
    const nav = page.el("#nav").innerHTML;
    assert.match(nav, /<h1>Yard<\/h1><button type="button" class="gear top" data-go="settings" aria-label="Settings"/);
    assert.match(nav, /<div class="foot">[\s\S]*class="gear low" data-go="settings"[\s\S]*<\/div>$/);
  }
  const css = fs.readFileSync(path.join(__dirname, "app.css"), "utf8"), phone = css.slice(css.indexOf("@media (max-width: 899px)"));
  assert.match(css, /\.work \.gear\.top \{ display: none; \}/, "from 900px the top gear is not drawn");
  assert.match(phone, /\.work \.gear\.top \{ display: flex; order: -1; \}/);
  assert.match(phone, /\.work \.gear\.low \{ display: none; \}/);
});

test("the gear goes to #settings, and each Settings row opens a screen of its own with a way back", async () => {
  const page = await liveAt("#needs", []);
  await page.click({ dataset: { go: "settings" } });
  assert.equal(page.ctx.location.hash, "settings");
  page.go("#settings"); await settle();
  assert.match(page.el("#thread").innerHTML, /<h2>Settings<\/h2>/);
  const screen = async (row, ...want) => {
    page.go(`#settings/${row}`); await settle();
    const html = page.el("#thread").innerHTML;
    assert.match(html, /<a class="back" href="#settings">← Settings<\/a>/, row);
    for (const w of want) assert.match(html, w, row);
    return html;
  };
  await screen("models", /<h2>Models<\/h2>/, /data-setting="models\.fix"/, /data-setting="roles\.surveyor\.model"/,
    /fiber\/codex\/gpt-6\.1-terra, claude-sonnet-5-5 <span class="note">default claude-sonnet-5-5<\/span>/,
    /Set by Flywheel .*: claude weekly at 9%, resets Thursday/, /Bound: model names from the file&#39;s pool/);
  const limits = await screen("limits", /<h2>Limits and timeouts<\/h2>/, /data-setting="jobs\.job_timeout_secs"/, /Set by You .*: the big builds run long this week/,
    /The default, from the config file\./, /Bound: 60 to 86400/);
  assert.doesNotMatch(limits, /models\.fix|console\.file/);
  await screen("files", /<h2>Files<\/h2>/, /240\.0 MB of 4768\.4 MB used\./, /data-setting="console\.file_max_bytes"/, /data-setting="console\.files_max_total_bytes"/,
    /data-setting="console\.file_kinds"/, /Script hosts a file may load from<\/p><p class="sv">cdnjs\.cloudflare\.com<\/p><p class="note">Changed in the config file/);
  await screen("passkey/1", /<h2>phone<\/h2>/, /Built into this kind of device/, /data-pk-rename="1"/, /data-pk-remove="1" >Remove/);
  await screen("backups", /The last one<\/dt><dd>[^<]+<\/dd>/, /Where they go<\/dt><dd>box: \/srv\/yard\/backups<\/dd>/);
  await screen("answers", /<h2>Answers recorded for you<\/h2>/, /Not what I said/);
  await screen("roles", /href="#settings\/r\/flywheel"/);
  await screen("hidden", /<h2>Hidden channels<\/h2>/);
  page.go("#settings"); await settle();
  await page.click({ dataset: { push: "sheet" } });
  assert.equal(page.el("#sheet").open, true, "Notifications opens the notification sheet");
  assert.match(page.el("#sheet-body").innerHTML, /Send a notification when/);
  // A role opens its sheet from Settings.
  assert.deepEqual(JSON.parse(page.run(`JSON.stringify(parseRoute("#settings/r/flywheel"))`)), { view: "settings", open: { kind: "r", id: "flywheel" } });
  assert.deepEqual(JSON.parse(page.run(`JSON.stringify(parseRoute("#settings/passkey/3"))`)), { view: "settings", open: null, row: "passkey/3" });
  page.go("#settings"); await settle();
  assert.doesNotMatch(page.el("#thread").innerHTML, /class="back"/);
});

/* ---------- Hidden channels (console-api.md Amendment 2026-12-06 (10), ticket 39) ---------- */
test("Hidden channels at 390px and 1280px: a row at the foot of Channels only while one is hidden, listing them by latest post; a hidden channel offers Show in sidebar and a shown one Hide under More", async () => {
  for (const wide of [false, true]) {
    const at = wide ? "1280px" : "390px", posts = [], base = live(posts);
    const hiding = slugs => async (url, opt) => {
      if (String(url).replace("https://yard.example/", "") !== "api/nav") return base(url, opt);
      const nav = fixture("nav.json");
      for (const w of nav.works) if (slugs.includes(w.slug)) Object.assign(w, { hidden: true, unread: 0 });
      return { ok: true, status: 200, text: async () => JSON.stringify(nav) };
    };
    const none = await liveAt("#needs", posts, undefined, { wide, fetch: hiding([]) });
    assert.doesNotMatch(none.el("#nav").innerHTML, /Hidden channels|data-go="hidden"/, `${at}: no row while none is hidden`);
    const page = await liveAt("#needs", posts, undefined, { wide, fetch: hiding(["fiber-cutover", "eval"]) });
    const nav = page.el("#nav").innerHTML;
    assert.match(nav, /data-go="hidden" >\s*<span>Hidden channels<\/span><span class="n">2<\/span>/, `${at}: the row with its count`);
    assert.ok(nav.indexOf('data-go="new-stream"') < nav.indexOf('data-go="hidden"') && nav.indexOf('data-go="hidden"') < nav.indexOf("<h2>Direct</h2>"), `${at}: at the foot of Channels`);
    assert.doesNotMatch(nav, /data-go="w\/(eval|fiber-cutover)"/, `${at}: a hidden channel is not in Channels`);
    assert.match(nav, /data-go="w\/identities"/);
    await page.click({ dataset: { go: "hidden" } });
    assert.equal(page.ctx.location.hash, "hidden");
    page.go("#hidden"); await settle();
    assert.equal(page.el("#app").dataset.view, "pane", `${at}: Hidden channels is a place of its own`);
    const list = page.el("#thread").innerHTML;
    assert.match(list, /<h2>Hidden channels<\/h2>/);
    assert.deepEqual([...list.matchAll(/href="#w\/([^"]+)"/g)].map(m => m[1]), ["eval", "fiber-cutover"], `${at}: by latest post`);
    page.go("#w/fiber-cutover"); await settle();
    assert.match(page.el("#thread").innerHTML, /data-hide="fiber-cutover" data-hide-to="false">Show in sidebar<\/button>/, `${at}: a hidden channel offers Show in sidebar`);
    assert.doesNotMatch(page.el("#thread").innerHTML, /data-chanmore/);
    await page.click({ dataset: { hide: "fiber-cutover", hideTo: "false" } });
    assert.deepEqual(posts.splice(0), [["api/works/fiber-cutover/hidden", { hidden: false }, false]]);
    page.go("#w/identities"); await settle();
    assert.doesNotMatch(page.el("#thread").innerHTML, /Show in sidebar/, `${at}: a shown channel has no Show in sidebar`);
    assert.match(page.el("#thread").innerHTML, /data-chanmore="identities" aria-haspopup="dialog" aria-label="More"/);
    await page.click({ dataset: { chanmore: "identities" } });
    assert.equal(page.el("#sheet").open, true);
    assert.match(page.el("#sheet-body").innerHTML, /data-hide="identities" data-hide-to="true">Hide<\/button>/);
    await page.click({ dataset: { hide: "identities", hideTo: "true" } });
    assert.deepEqual(posts.splice(0), [["api/works/identities/hidden", { hidden: true }, false]]);
    page.go("#general"); await settle();
    assert.doesNotMatch(page.el("#thread").innerHTML, /data-chanmore|data-hide=/, `${at}: General cannot be hidden`);
  }
});

test("a row with nothing to show says so and still opens; a passkey whose kind is unknown draws no kind; the last passkey cannot be removed", async () => {
  const fetch = systemWith([], j => { j.passkeys = [{ id: 7, label: "only", kind: "unknown", created_at: 1796200000000, last_used_at: null }]; j.recorded_answers = []; });
  const page = boot({ fixtures: false, fetch, hash: "#settings", wide: true });
  await settle();
  const html = page.el("#thread").innerHTML;
  assert.match(html, /href="#settings\/answers"><span class="title">Answers recorded for you<\/span><span class="meta">None in 30 days<\/span>/);
  page.go("#settings/answers"); await settle();
  assert.match(page.el("#thread").innerHTML, /<p>None in 30 days\.<\/p>/);
  page.go("#settings/passkey/7"); await settle();
  const key = page.el("#thread").innerHTML;
  assert.doesNotMatch(key, /<dt>Kind<\/dt>/);
  assert.match(key, /data-pk-remove="7" disabled>Remove/);
  assert.match(key, /This is your only passkey/);
});

test("a setting's sheet sends the owner's yard set with its typed value and why, and Use the default clears it", async () => {
  const posts = [];
  const page = await liveAt("#settings/limits", posts);
  await page.click({ dataset: { setting: "jobs.job_timeout_secs" } });
  assert.equal(page.el("#sheet").open, true);
  assert.match(page.el("#sheet-body").innerHTML, /Now 7200; the default is 3600\. Bound: 60 to 86400\./);
  assert.match(page.el("#sheet-body").innerHTML, /data-set-clear="jobs\.job_timeout_secs">Use the default/);
  // No reason: refused here, nothing sent.
  page.el("#set-value").value = "5400"; page.el("#set-why").value = "  ";
  await page.click({ dataset: { sheet: "ok" } });
  assert.equal(posts.length, 0);
  assert.match(page.el("#toast").textContent, /Say why/);
  page.el("#set-why").value = "nights are quiet";
  await page.click({ dataset: { sheet: "ok" } });
  assert.deepEqual(posts.pop(), ["api/settings", { key: "jobs.job_timeout_secs", value: 5400, why: "nights are quiet" }, false], "a session write, not one-use");
  await page.click({ dataset: { setting: "jobs.job_timeout_secs" } });
  page.el("#set-why").value = "back to normal";
  await page.click({ dataset: { setClear: "jobs.job_timeout_secs" } });
  assert.deepEqual(posts.pop(), ["api/settings", { key: "jobs.job_timeout_secs", clear: true, why: "back to normal" }, false]);
  // A list is sent as a list.
  page.go("#settings/files"); await settle();
  await page.click({ dataset: { setting: "console.file_kinds" } });
  page.el("#set-value").value = "png, jpeg ,pdf"; page.el("#set-why").value = "images and pages only";
  await page.click({ dataset: { sheet: "ok" } });
  assert.deepEqual(posts.pop(), ["api/settings", { key: "console.file_kinds", value: ["png", "jpeg", "pdf"], why: "images and pages only" }, false]);
});

test("a passkey's screen renames it and removes it behind a sheet", async () => {
  const posts = [];
  const page = await liveAt("#settings/passkey/2", posts);
  page.el("#pk-label").value = " old laptop ";
  await page.click({ dataset: { pkRename: "2" } });
  assert.deepEqual(posts.pop(), ["api/passkeys/2", { label: "old laptop" }, false]);
  await page.click({ dataset: { pkRemove: "2" } });
  assert.equal(page.el("#sheet").open, true);
  assert.match(page.el("#sheet-body").innerHTML, /Remove this passkey\?/);
  await page.click({ dataset: { sheet: "ok" } });
  assert.deepEqual(posts.pop(), ["api/passkeys/2", { remove: true }, false]);
  assert.equal(page.ctx.location.hash, "settings", "back to Settings once it is gone");
});

test("a passkey's name being typed survives a poll, and the name and a setting's value are plain textareas", async () => {
  const page = await liveAt("#settings/passkey/2", []);
  assert.match(page.el("#thread").innerHTML, /<textarea id="pk-label"/);
  page.el("#pk-label").value = "typing a new na";
  page.run("renderPane()");
  assert.equal(page.el("#pk-label").value, "typing a new na", "the redraw kept the draft");
  const posts = [];
  const p2 = await liveAt("#settings/files", posts);
  await p2.click({ dataset: { setting: "console.file_kinds" } });
  assert.match(p2.el("#sheet-body").innerHTML, /<textarea id="set-value"/);
});

test("the three stopping controls work from Settings with the sheets they have today", async () => {
  const posts = [];
  const page = await liveAt("#settings", posts);
  await page.click({ dataset: { action: "restart-workers" } });
  assert.equal(page.el("#sheet").open, true);
  assert.match(page.el("#sheet-body").innerHTML, /Restart yardd's workers/);
  await page.click({ dataset: { sheet: "ok" } });
  assert.deepEqual(posts.slice(-2).map(p => p[0]), ["auth/challenge", "api/actions/restart-workers"]);
  assert.equal(posts.at(-1)[2], true, "signed, as from System");
  page.el("#sheet").close();
  await page.click({ dataset: { action: "restart-role" } });
  assert.match(page.el("#sheet-body").innerHTML, /Restart a role/);
  await page.click({ dataset: { sheet: "ok" } });
  assert.equal(posts.at(-1)[0], "api/actions/restart-role");
  assert.ok("role" in posts.at(-1)[1], "the role picked is sent");
  page.el("#sheet").close();
  await page.click({ dataset: { action: "stop-lane" } });
  for (let i = 0; i < 20 && !/Stop a lane/.test(page.el("#sheet-body").innerHTML); i++) await tick();   // it reads the tickets first
  assert.match(page.el("#sheet-body").innerHTML, /Stop a lane/);
  page.el("#sl-why").value = "it loops";
  await page.click({ dataset: { sheet: "ok" } });
  assert.equal(posts.at(-1)[0], "api/actions/stop-lane");
  assert.equal(posts.at(-1)[1].why, "it loops");
});

(async () => {
  let failed = 0;
  for (const [name, fn] of cases) {
    booted.length = 0;   // settle waits on this test's pages only
    try { await fn(); } catch (e) { failed++; console.error(`app.test.js: FAIL ${name}\n  ${e.message}`); }
  }
  if (failed) process.exit(1);
  console.log(`app.test.js: ${cases.length} cases pass`);
})();

test("the role sheet shows each day's activations beside the long session's recorded day", async () => {
  const page = boot({ fixtures: true, fetch: down });
  const read = name => JSON.parse(fs.readFileSync(path.join(__dirname, `fixtures/roles/${name}.json`), "utf8"));
  const html = page.run(`roleView(${JSON.stringify(read("flywheel"))}, { topics: [] }, ${JSON.stringify(read("flywheel/activations"))})`);
  assert.match(html, /Usage, last 7 days/);
  assert.match(html, /2026-12-02<\/span><span class="meta">2 activations · misses 1 by itself, 1 by others/);
  assert.match(html, /Activations: in 8 · cache read 108,073 · cache write 25,027 · out 3,619 · wall 13 min/);
  assert.match(html, /Long session: in 412 · cache read 9,830,000 · cache write 402,000 · out 61,400 · wall 360 min · 37 turns/);
  assert.match(html, /2026-12-01<\/span><span class="meta">0 activations[^]*?Long session: not recorded/);
  assert.match(page.run(`roleView(${JSON.stringify(read("flywheel"))}, { topics: [] }, undefined)`), /Usage, last 7 days/);
});

test("the role sheet lists the role's live repo decisions and marks a lapsed one", async () => {
  const page = boot({ fixtures: true, fetch: down });
  const role = JSON.parse(fs.readFileSync(path.join(__dirname, "fixtures/roles/flywheel.json"), "utf8"));
  const html = page.run(`roleView(${JSON.stringify(role)}, { topics: [] })`);
  assert.match(html, /Repo rules not yet in a document/);
  assert.match(html, /<span class="id">P-1<\/span><span class="tag red">lapsed<\/span>/);
  assert.match(html, /<span class="tag amber">pending<\/span>/);
  assert.match(html, /docs\/design\/worker\.md · t-59/);
});

/* ---------- t-214: channels ---------- */
const navClass = (page, go) => (page.el("#nav").innerHTML.match(new RegExp(`class="([^"]*)" data-go="${go}"`)) || [])[1];

test("the left column says Channels; a row is marked while it holds an unread thread, and the mark changes no count", async () => {
  const page = await at("#needs");
  const html = page.el("#nav").innerHTML;
  for (const word of [">Channels<", "New channel"]) assert.ok(html.includes(word), word);
  assert.doesNotMatch(html, />Standing</);
  assert.doesNotMatch(html, /piece of work|Streams/i);
  assert.match(navClass(page, "w/eval"), /\bunread\b/);
  assert.match(html, /data-go="w\/eval"[^>]*>\s*<span>Eval<span class="sr">, unread<\/span>/);
  assert.doesNotMatch(navClass(page, "w/fiber-cutover"), /unread/);   // yardd counts none
  assert.match(navClass(page, "general"), /\bunread\b/);
  assert.match(navClass(page, "dm/coordinator"), /\bunread\b/);
  // The mark is the only difference: every count stays as it was.
  const counts = h => [...h.matchAll(/<span class="n[^"]*">[^<]*/g)].map(m => m[0]);
  const bare = page.el("#nav").innerHTML;
  page.run(`data.nav.works.forEach(w => { w.unread = 3; }); renderNav()`);
  assert.deepEqual(counts(page.el("#nav").innerHTML), counts(bare));
});

/* ---------- t-279: the left column as home, from 900px ---------- */
const navText = page => page.el("#nav").innerHTML.replace(/<span class="sr">[^<]*<\/span>/g, "").replace(/<[^>]+>/g, " ").replace(/\s+/g, " ").trim();

test("at 1280px the left column holds Inbox with its count, Channels, Direct, then Yard with System, in that order", async () => {
  const page = await at("#w/eval");
  const html = page.el("#nav").innerHTML;
  const order = ['data-go="inbox"', "<h2>Channels</h2>", 'data-go="w/eval"', 'data-go="w/identities"', 'data-go="w/fiber-cutover"', 'data-go="w/flaky-tests"',
    'data-go="general"', "<h2>Direct</h2>", 'data-go="dm/surveyor"', 'data-go="dm/design"', "<h2>Yard</h2>", 'data-go="system"'].map(k => html.indexOf(k));
  assert.ok(order.every((i, n) => i >= 0 && (n === 0 || i > order[n - 1])), `the rows in order: ${order} ${html}`);
  assert.match(html, /data-go="inbox" >\s*<span>Inbox<span class="sr">, unread<\/span><\/span><span class="n ask">5<span class="sr"> need you<\/span><\/span>/);
  for (const r of ["surveyor", "flywheel", "switchyard", "coordinator", "design"]) assert.match(html, new RegExp(`data-go="dm/${r}"`), `a row for ${r}`);
  assert.equal((html.match(/<h2>/g) || []).length, 3, "three headings: Channels, Direct and Yard");
  await page.click({ dataset: { go: "inbox" } });
  assert.equal(page.ctx.location.hash, "inbox", "Inbox opens Inbox");
  page.go("inbox"); await settle();
  assert.match(page.el("#nav").innerHTML, /data-go="inbox" aria-current="true"/);
  await page.click({ dataset: { go: "system" } });
  assert.equal(page.ctx.location.hash, "system", "System opens System");
  page.go("needs"); await settle();
  assert.equal(page.run("state.view"), "inbox", "#needs opens Inbox too");
});

test("every row's count is the threads that need the owner and its name is bold while one is unread; a role's row draws a session dot and its activity with no words", async () => {
  const page = await at("#inbox");
  page.run(`Object.assign(data.nav.works[0], { needs_you: 0, unread: 0, open: 7 });
    Object.assign(data.nav.direct[0], { needs_you: 2, unread: 1, reading: true, activity: "working" });
    Object.assign(data.nav.direct[1], { needs_you: 0, unread: 0, reading: false, activity: "has_it" });
    renderNav()`);
  const html = page.el("#nav").innerHTML, rowOf = go => html.slice(html.indexOf(`data-go="${go}"`), html.indexOf("</button>", html.indexOf(`data-go="${go}"`)));
  assert.doesNotMatch(rowOf("w/eval"), /class="n/, "a channel with no thread owed shows no count, whatever is open");
  assert.match(rowOf("w/identities"), /<span class="n ask">1<span class="sr"> need you/);
  assert.match(navClass(page, "w/identities"), /\bunread\b/);
  assert.doesNotMatch(navClass(page, "w/eval"), /unread/);
  assert.match(navClass(page, "dm/surveyor"), /\bneeds\b.*\bunread\b/);
  assert.doesNotMatch(navClass(page, "dm/switchyard"), /unread/);
  // Bold follows unread alone (D-279-1): unread with nothing owed is marked, owed with nothing unread is not, and Inbox follows the rows' unread.
  page.run(`Object.assign(data.nav.direct[2], { needs_you: 0, unread: 1 }); Object.assign(data.nav.direct[1], { needs_you: 3, unread: 0 }); renderNav()`);
  assert.match(navClass(page, "dm/switchyard"), /\bunread\b/);
  assert.doesNotMatch(navClass(page, "dm/switchyard"), /needs/);
  assert.match(navClass(page, "dm/flywheel"), /\bneeds\b/);
  assert.doesNotMatch(navClass(page, "dm/flywheel"), /unread/);
  assert.match(navClass(page, "inbox"), /\bunread\b/, "Inbox is bold while any row holds an unread thread");
  page.run(`for (const r of [...data.nav.works, data.nav.general, ...data.nav.direct]) r.unread = 0; renderNav()`);
  assert.doesNotMatch(navClass(page, "inbox"), /unread/, "and not while none does, whatever its count");
  assert.match(rowOf("dm/surveyor"), /<span class="n ask">2<span class="sr"> need you/);
  assert.match(rowOf("dm/surveyor"), /<i class="dot live" data-role="surveyor"/, "the session dot on the mark");
  assert.match(rowOf("dm/surveyor"), /<span class="activity moving"><span class="ind" aria-hidden="true"><\/span><span class="sr">, working<\/span><\/span>/);
  assert.match(rowOf("dm/flywheel"), /<i class="dot" data-role="flywheel"/);
  assert.match(rowOf("dm/flywheel"), /<span class="activity"><span class="ind" aria-hidden="true"><\/span><span class="sr">, has it<\/span><\/span>/);
  assert.doesNotMatch(rowOf("dm/switchyard"), /activity/, "no indicator for a role doing nothing");
  assert.doesNotMatch(navText(page), /working|has it|reading/i, "the indicator carries no words on screen");
});

test("the left column holds no Needs you row, no Archived entry, no Between roles row and no home link", async () => {
  for (const hash of ["#inbox", "#w/eval", "#dm/coordinator", "#system"]) for (const wide of [true, false]) {
    const page = await at(hash, { wide });
    const html = page.el("#nav").innerHTML, text = navText(page);
    assert.doesNotMatch(text, /Needs you|Archived?|Between roles|Home|All threads/i, `${hash}: ${text}`);
    assert.doesNotMatch(html, /data-go="(needs|archive|between|home|all)"|href="#(home|all|needs)"/, `${hash}: ${html}`);
  }
});

test("the left column's colours follow the device, light and dark", () => {
  const css = fs.readFileSync(path.join(__dirname, "app.css"), "utf8");
  const dark = css.slice(css.indexOf("@media (prefers-color-scheme: dark)"));
  const light = css.slice(0, css.indexOf("@media (prefers-color-scheme: dark)"));
  for (const token of ["--ballast", "--owner", "--quiet", "--ink", "--sheet"]) {
    assert.match(light, new RegExp(`${token}: #`), `${token} in light`);
    assert.match(dark, new RegExp(`${token}: #`), `${token} in dark`);
  }
  const live = css.match(/\.work \.dot\.live \{[^}]*\}/)[0], act = css.match(/\.activity\.moving \.ind \{[^}]*\}/)[0];
  for (const rule of [live, act]) assert.doesNotMatch(rule.replace(/var\([^)]*\)/g, ""), /#[0-9a-f]{3,6}/i, `${rule} takes its colours from the tokens`);
});

test("with two unread threads in a channel, opening the newer leaves it marked and opening the other clears it", async () => {
  const seen = {}, last = { 10: 18, 11: 20 }, posts = [], inner = live(posts);   // 10 is older than 11; each is unread until yardd holds a look at its newest post
  const json = body => ({ ok: true, status: 200, text: async () => JSON.stringify(body) });
  const fetchFn = async (url, opt) => {
    const u = String(url).replace("https://yard.example/", ""), m = u.match(/^api\/topics\/(\d+)\/seen$/);
    if (opt && opt.method === "POST" && m) { seen[m[1]] = Math.max(seen[m[1]] || 0, JSON.parse(opt.body).post); return inner(url, opt); }
    if (u === "api/nav") {
      const nav = fixture("nav.json"), row = nav.works.find(w => w.slug === "identities");
      row.unread = Object.keys(last).filter(id => (seen[id] || 0) < last[id]).length;
      return json(nav);
    }
    if (u === "api/topics/11") return json({ ...fixture("threads/10.json"), id: 11, last_id: 20 });
    return inner(url, opt);
  };
  const page = boot({ fixtures: false, fetch: fetchFn, hash: "#needs", wide: true });
  await settle();
  assert.equal(page.run(`data.nav.works.find(w => w.slug === "identities").unread`), 2);
  assert.match(navClass(page, "w/identities"), /\bunread\b/);
  page.go("w/identities/topic/11"); await settle();
  await page.run("refresh()"); await settle();
  assert.equal(seen[11], 20, "the page told yardd it saw the newer thread");
  assert.equal(seen[10], undefined);
  assert.match(navClass(page, "w/identities"), /\bunread\b/, "the older thread is still unread");
  page.go("w/identities/topic/10"); await settle();
  await page.run("refresh()"); await settle();
  assert.equal(seen[10], 18);
  assert.doesNotMatch(navClass(page, "w/identities"), /unread/);
});

test("the bar's members are every member's mark, the owner first, and their count; they name everyone and a press lists them", async () => {
  const page = await at("#w/identities/topic/10");
  const head = page.el("#thread").innerHTML.match(/<header class="one">[\s\S]*?<\/header>/)[0];
  const btn = head.match(/<button type="button" class="people"[\s\S]*?<\/button>/)[0];
  const names = "You, Surveyor, Design, Switchyard, Flywheel and Coordinator";
  assert.match(btn, new RegExp(`aria-label="6 members: ${names}"`), "focusing the marks names every member");
  assert.match(btn, new RegExp(`<span class="tip" role="tooltip" aria-hidden="true">${names}</span>`), "and so does hovering them");
  assert.deepEqual([...btn.matchAll(/data-role="([^"]+)"/g)].map(m => m[1]), ["owner", "surveyor", "design", "switchyard", "flywheel", "coordinator"], "the owner's mark first, then a mark for every member, six here");
  assert.match(btn, /<span class="n" aria-hidden="true">6<\/span>/, "the count is every member");
  // The owner not a member: no owner's mark, the members in the thread's order.
  const two = page.run(`threadHead({ ...data["topics/10"], members: ["design", "flywheel"] }, "")`).match(/<button type="button" class="people"[\s\S]*?<\/button>/)[0];
  assert.deepEqual([...two.matchAll(/data-role="([^"]+)"/g)].map(m => m[1]), ["design", "flywheel"]);
  assert.match(two, /aria-label="2 members: Design and Flywheel"/);
  // A press, which is what Enter or Space on the focused button gives, lists them in a sheet.
  page.document.activeElement = { dataset: { people: "10" } };
  assert.equal(page.key("Enter").prevented, false, "Enter on the focused marks is left to the button, which presses it");
  page.run(`data["topics/10"] = { ...data["topics/10"], members: ["design", "flywheel"] }`);
  await page.click({ dataset: { people: "10" } });
  assert.equal(page.el("#sheet").open, true);
  const sheet = page.el("#sheet-body").innerHTML;
  assert.match(sheet, /<h3 id="sheet-title">2 members<\/h3>/);
  assert.deepEqual([...sheet.matchAll(/<li>[\s\S]*?<span>([^<]+)<\/span><\/li>/g)].map(m => m[1]), ["Design", "Flywheel"]);
});

test("Direct with a standing topic replies into it whatever else is open; with none, the old rule holds", async () => {
  const posts = [];
  const page = await liveAt("#dm/coordinator", posts);
  assert.equal(page.run(`data["direct/coordinator"].standing`), 90);
  page.run(`data["direct/coordinator"] = { ...data["direct/coordinator"], topics: data["direct/coordinator"].topics.concat([{ ...data["direct/coordinator"].topics[0], id: 95, title: "Split out" }]) }; renderPane()`);
  const send = async text => { box(page, "dm.coordinator", text); await page.click({ dataset: { send: "dm.coordinator" }, disabled: false }); return posts.pop(); };
  assert.deepEqual(await send("to the standing topic"), ["api/topics/90/reply", { text: "to the standing topic", reply_to: null, tags: [], cc: [] }, false]);
  page.run(`data["direct/coordinator"].standing = null`);
  assert.deepEqual(await send("old rule"), ["api/topics/95/reply", { text: "old rule", reply_to: null, tags: [], cc: [] }, false], "with none, the newest open thread");
});

test("Direct: a post of a split-out thread, picked with its Reply control, is answered in that thread, not the standing topic", async () => {
  const posts = [], inner = live(posts), root = fixture("threads/90.json");
  const split = { ...root, id: 95, title: "Split out", last_id: 96, posts: root.posts.map((p, i) => ({ ...p, id: 95 + i })) };
  const fetchFn = async (url, opt) => /api\/topics\/95$/.test(String(url)) && !(opt && opt.method === "POST") ? { ok: true, status: 200, text: async () => JSON.stringify(split) } : inner(url, opt);
  const page = boot({ fixtures: false, fetch: fetchFn, hash: "#dm/coordinator/topic/95", wide: true });
  await settle();
  assert.equal(page.run(`data["direct/coordinator"].standing`), 90);
  await page.click({ dataset: { sel: "96" } });
  box(page, 95, "into the split-out thread");
  await page.click({ dataset: { send: "95" }, disabled: false });
  assert.deepEqual(posts.pop(), ["api/topics/95/reply", { text: "into the split-out thread", reply_to: 96, tags: [], cc: [] }, false]);
});

test("t-<n> links to a ticket yardd holds, in a body and a headline; an unknown id stays text", async () => {
  const page = await at("#w/identities/topic/10");
  await Promise.all(["t-49", "t-9999"].map(id => page.run(`askTicket(${JSON.stringify(id)})`)));   // each lookup, awaited
  const html = page.run(`mdHtml("see t-49 and t-9999")`);
  assert.match(html, /see <a href="#w\/identities\/t\/t-49" data-ticket="t-49">t-49<\/a> and t-9999<\/p>/);
  page.run(`const q = data["topics/10"].posts.at(-1), p = data["topics/10"].posts.filter(p => p.kind !== "event" && p !== q).at(-1);
    q.headline = "About t-49 now, not PR #123"; p.headline = "A note"; p.text = "Body names t-49 and t-9999."; renderOpen(true)`);
  const thread = page.el("#thread").innerHTML;
  assert.match(thread, /About <a href="#w\/identities\/t\/t-49" data-ticket="t-49">t-49<\/a> now, not PR #123<\/p>/, "a #<id> in a headline stays text");
  assert.match(thread, /About <a href="#w\/identities\/t\/t-49" data-ticket="t-49">t-49<\/a> now/);
  assert.match(thread, /Body names <a href="#w\/identities\/t\/t-49" data-ticket="t-49">t-49<\/a> and t-9999\./);
});

test("a channel list's rows link t-<n> in a headline once the ticket is known", async () => {
  const page = await at("#needs");
  const row = h => page.run(`threadRow({ id: 10, title: "T", muted: false, state: "closed", members: ["owner"], owes: [], kind: "note", last_from: "design", last_at: 1, last: "plain", headline: ${JSON.stringify(h)}, activity: null }, true)`);
  assert.match(row("Fixed t-49"), /Fixed t-49<\/span>/, "text until the ticket is known");
  await page.run(`askTicket("t-49")`);
  assert.match(row("Fixed t-49"), /Fixed <a href="#inbox\/t\/t-49" data-ticket="t-49">t-49<\/a><\/span>/);
  assert.match(row("<b>x</b> t-49"), /&lt;b&gt;x&lt;\/b&gt; <a /, "nothing else is markup");
});

test("a ticket lookup answered after the box was cancelled or replaced does not open the ticket or close another sheet", async () => {
  let release;
  const gate = new Promise(r => { release = r; });
  const page = boot({ fixtures: true, wide: true, hash: "#needs", fetch: async url => {
    if (/fixtures\/tickets\/t-49\.json$/.test(url)) { await gate; return { ok: true, status: 200, text: async () => "{}", json: async () => ({}) }; }
    return fromFixtures(url);
  } });
  await settle();
  const press = async (n) => { page.key("g"); page.key("t"); page.el("#gt-num").value = n; return page.click({ dataset: { goticket: "" } }); };
  // cancelled before the answer
  const first = press("49");
  await page.click({ dataset: { sheet: "cancel" } });
  release();
  await first; await settle();
  assert.equal(page.ctx.location.hash, "#needs", "a dismissed box does not navigate");
  // another sheet opened meanwhile
  page.run(`actionSheet("Other", "")`);
  assert.equal(page.el("#sheet").open, true);
  const second = page.run(`goTicket()`);
  await second;
  assert.equal(page.el("#sheet").open, true, "the other sheet stays open");
  assert.equal(page.ctx.location.hash, "#needs");
});

test("a ticket that did not answer does not hold up the next refresh's polls", async () => {
  let navCalls = 0;
  const page = boot({ fixtures: true, wide: true, hash: "#needs", fetch: async url => {
    if (/fixtures\/tickets\/t-77\.json$/.test(url)) return new Promise(() => {});   // never answers
    if (/fixtures\/nav\.json$/.test(url)) navCalls++;
    return fromFixtures(url);
  } });
  await settle();
  page.run(`ticketIds.set("t-77", false)`);
  const before = navCalls;
  page.run(`refresh()`);
  await settle();
  assert.ok(navCalls > before, "nav is polled while the ticket lookup is still out");
});

test("a ticket yardd did not hold becomes a link once it does, without a reload", async () => {
  let created = false;
  const page = boot({ fixtures: true, wide: true, hash: "#needs", fetch: async url => /fixtures\/tickets\/t-77\.json$/.test(url) ? (created ? { ok: true, status: 200, text: async () => "{}", json: async () => ({}) } : down()) : fromFixtures(url) });
  await settle();
  await page.run(`askTicket("t-77")`);
  assert.doesNotMatch(page.run(`mdHtml("see t-77")`), /<a /);
  created = true;
  await page.run(`refresh()`);   // each refresh asks again about an id that was text
  assert.match(page.run(`mdHtml("see t-77")`), /<a href="#inbox\/t\/t-77" data-ticket="t-77">t-77<\/a>/);
});


test("t-<n> after punctuation links, in a body and a headline; inside a word or path it does not", async () => {
  const page = await at("#w/identities/topic/10");
  await page.run(`askTicket("t-49")`);
  const link = `<a href="#w/identities/t/t-49" data-ticket="t-49">t-49</a>`;
  const html = page.run(`mdHtml("See [t-49] and ticket:t-49, also \\"t-49\\"; but pre-t-49, a/t-49 and x.t-49 stay text")`);
  assert.match(html, new RegExp(`See \\[${link}\\] and ticket:${link}, also &quot;${link}&quot;; but pre-t-49, a/t-49 and x\\.t-49 stay text`));
  assert.equal(page.run(`headHtml("See [t-49] and ticket:t-49, pre-t-49")`), `See [${link}] and ticket:${link}, pre-t-49`);
});

test("a ticket lookup that failed is asked again at the next refresh, and the reference becomes a link", async () => {
  let state = "fail";
  const page = boot({ fixtures: true, wide: true, hash: "#needs", fetch: async url => {
    if (!/fixtures\/tickets\/t-77\.json$/.test(url)) return fromFixtures(url);
    if (state === "fail") throw new Error("offline");
    return { ok: true, status: 200, text: async () => "{}", json: async () => ({}) };
  } });
  await settle();
  await page.run(`askTicket("t-77")`);
  assert.doesNotMatch(page.run(`mdHtml("see t-77")`), /<a /);
  state = "up";
  await page.run(`refresh()`);   // the connection is back: the refresh asks again, though no response changed
  assert.match(page.run(`mdHtml("see t-77")`), /<a href="#inbox\/t\/t-77" data-ticket="t-77">t-77<\/a>/);
});


test("New standing channel is its own control, with or without standing channels, and opens the form with the switch on", async () => {
  const nav = fixture("nav.json");
  nav.works = nav.works.filter(w => w.kind === "work");
  const page = boot({ fixtures: true, wide: true, hash: "#needs", fetch: async url => /fixtures\/nav\.json$/.test(url) ? { ok: true, status: 200, text: async () => JSON.stringify(nav) } : fromFixtures(url) });
  await settle();
  assert.match(page.el("#nav").innerHTML, /data-go="new-work" >New channel<\/button>\s*<button type="button" class="add" data-go="new-stream" >New standing channel<\/button>\s*<h2>Direct<\/h2>/, "it follows New channel and ends the Channels section");
  await page.click({ dataset: { go: "new-stream" } });
  assert.equal(page.ctx.location.hash, "inbox/new/stream");
  page.go("needs/new/stream");   // the browser's hashchange
  const form = page.el("#thread").innerHTML;
  assert.match(form, /<span id="nw-title">New standing channel<\/span>/);
  assert.match(form, /id="nw-stream" data-stream checked/);
  assert.match(form, /id="nw-keeper-field">/);
  assert.match(form, />Open standing channel<\/button>/);
  assert.match(page.el("#nav").innerHTML, /data-go="new-stream" aria-current="true"/);
});

test("g then t opens a box; an unknown number says so in one line and a known one opens the ticket", async () => {
  const page = await at("#needs");
  page.key("g"); page.key("t");
  assert.equal(page.el("#sheet").open, true);
  assert.match(page.el("#sheet-body").innerHTML, /id="gt-num"/);
  page.el("#gt-num").value = "9999";
  await page.click({ dataset: { goticket: "" } });
  assert.equal(page.el("#gt-line").textContent, "There is no ticket t-9999.");
  assert.equal(page.el("#sheet").open, true);
  page.el("#gt-num").value = "t-49";
  await page.click({ dataset: { goticket: "" } });
  assert.equal(page.el("#sheet").open, false);
  assert.equal(page.ctx.location.hash, "inbox/t/t-49");
});

test("the role sheet lists commitments, a repeating one with its fires and tokens", async () => {
  const page = boot({ fixtures: true, fetch: down });
  const role = JSON.parse(fs.readFileSync(path.join(__dirname, "fixtures/roles/flywheel.json"), "utf8"));
  const html = page.run(`roleView(${JSON.stringify(role)}, { topics: [] })`);
  assert.match(html, /<span class="id">C-2<\/span><span class="tag amber">fired<\/span><span class="meta">ticket:t-58:parked<\/span>/);
  assert.match(html, /<span class="id">C-5<\/span><span class="tag ">open<\/span><span class="meta">ticket:\*:parked:questions · repeats · fired 1 time · 0 tokens<\/span>/);
});

test("System shows each role's misses by the role and by others, over its last 7 days", async () => {
  const page = await liveAt("#system", []);
  const html = page.el("#thread").innerHTML;
  assert.match(html, /<h3>Misses marked, last 7 days<\/h3><table><thead><tr><th>Role<\/th><th>By the role<\/th><th>By others<\/th><\/tr><\/thead>/);
  assert.match(html, /<td>Flywheel<\/td><td>1<\/td><td>1<\/td>/);
  assert.match(html, /<td>Surveyor<\/td><td>0<\/td><td>0<\/td>/);
});

test("System shows a builds row per repo and host, a dash for no data, and one line with none", async () => {
  const page = await liveAt("#system", []);
  const html = page.el("#thread").innerHTML;
  assert.match(html, /<h3>Builds, last 7 days<\/h3><table><thead><tr><th>Repo<\/th><th>Host<\/th><th>Checks per ticket, mean \/ p90<\/th><th>Check, min<\/th>/);
  assert.match(html, /<td>example\/fiber<\/td><td>Box<\/td><td>2\.4 \/ 4<\/td><td>11\.5 \/ 19<\/td><td>3 \/ 6\.5<\/td><td>62\.3<\/td><td>1\.5 \/ 8<\/td><td>6\.2 \/ 9\.8<\/td><td>slot-0 14\.2, slot-1 12\.9<\/td><td>17 \/ 140\.5<\/td><td>2<\/td><td>1\.4 \/ 3\.1<\/td><\/tr>/);
  assert.match(html, /<td>example\/yard<\/td><td>Mac<\/td><td>–<\/td><td>4 \/ 7\.5<\/td><td>–<\/td><td>8\.1<\/td><td>0 \/ 0\.5<\/td><td>–<\/td><td>–<\/td><td>0 \/ 0<\/td><td>0<\/td><td>–<\/td><\/tr>/);
  page.run("data.system.repo_hosts = []");
  assert.match(page.run("systemHtml(data.system)"), /<h3>Builds, last 7 days<\/h3><p>No checks in the last 7 days<\/p>/);
});

test("System shows fix rounds by cause over the last 7 days, and says so with none", async () => {
  const page = await liveAt("#system", []);
  const html = page.el("#thread").innerHTML;
  assert.match(html, /<h3>Fix rounds by cause, last 7 days<\/h3><table><thead><tr><th>Cause<\/th><th>Rounds<\/th><th>Share<\/th><\/tr><\/thead>/);
  assert.match(html, /<td>spec gap<\/td><td>2\.0<\/td><td>50%<\/td>/);
  assert.match(html, /<td>implementation<\/td><td>0\.7<\/td><td>17%<\/td>/);
  assert.match(html, /Over 3 tickets merged\./);
  page.run(`data["rounds?days=7"] = { tickets: 0, per_ticket: [], by_cause: [], description_notes: [], park_moves: [], parks: [], waits: [], waits_from: 0, unassisted: { count: 0, total: 0 }, held: [], unseen_secs: 0, held_from: 0, blocked: [], blocked_from: 0 }`);
  assert.match(page.run("systemHtml(data.system)"), /No fix rounds in the last 7 days\./);
  // Fix rounds that were sent no finding (CI fixes) have no cause, but they ran.
  page.run(`data["rounds?days=7"] = { tickets: 1, per_ticket: [{ rounds: "0", tickets: 0 }, { rounds: "1", tickets: 1 }], by_cause: [], description_notes: [], park_moves: [], parks: [], waits: [], waits_from: 0, unassisted: { count: 0, total: 0 }, held: [], unseen_secs: 0, held_from: 0, blocked: [], blocked_from: 0 }`);
  const ci = page.run("systemHtml(data.system)");
  assert.doesNotMatch(ci, /No fix rounds/);
  assert.match(ci, /1 ticket needed fix rounds in the last 7 days; none was sent a finding/);
});

test("System shows where waiting went over the last 7 days, largest first, with the time not recorded", async () => {
  const now = 90400000 + 7 * 864e5;
  const page = boot({ fixtures: false, fetch: live([]), hash: "#system", wide: true, now });
  await settle();
  const html = page.el("#thread").innerHTML;
  assert.match(html, /<h3>Where waiting went, last 7 days<\/h3><table><thead><tr><th>Reason<\/th><th>Tickets<\/th><th>Total<\/th><th>Median<\/th><th>90th percentile<\/th><th>Most at once<\/th><th>Holding a lane<\/th><\/tr><\/thead>/);
  assert.match(html, /<tbody><tr><td>lane cap on box<\/td><td>1<\/td><td>167\.3 h<\/td>.*<tr><td>job cap on box<\/td><td>1<\/td><td>15 min<\/td><td>15 min<\/td><td>15 min<\/td><td>1<\/td><td>15 min<\/td><\/tr><tr><td>Not recorded<\/td><td><\/td><td>0 min<\/td>/);
  assert.match(html, /<a href="#parks" data-jump="parks">the parks report<\/a>/);
  assert.match(html, /<div id="parks"><h3>Merged with no help/);
  // An empty window says so; a record that starts inside the window says since when.
  page.run(`data["rounds?days=7"] = { ...data["rounds?days=7"], held: [], unseen_secs: 3600, held_from: ${now - 864e5} }`);
  const empty = page.run("systemHtml(data.system)");
  assert.match(empty, /<h3>Where waiting went, last 7 days \(since [^)]+\)<\/h3><p>No ticket waited in this window\. Not recorded: 1\.0 h\.<\/p>/);
});

test("System shows blocked time by the blocking ticket, ten rows, with Show all and Show fewer in place", async () => {
  const now = 90400000 + 7 * 864e5;
  const page = boot({ fixtures: false, fetch: live([]), hash: "#system", wide: true, now });
  await settle();
  const html = page.el("#thread").innerHTML;
  assert.match(html, /Where waiting went[\s\S]*<h3>Blocked on a ticket, last 7 days<\/h3><table id="blocked-rows">[\s\S]*<td><a href="#system\/t\/t-5">t-5<\/a> Stuck<\/td><td>open<\/td><td>1<\/td><td>30 min<\/td><td>30 min<\/td>/);
  page.run(`data["rounds?days=7"] = { ...data["rounds?days=7"], blocked: [] }`);
  page.run("renderPane()");
  assert.match(page.el("#thread").innerHTML, /<h3>Blocked on a ticket, last 7 days<\/h3><p>None\.<\/p>/);
  const rows = Array.from({ length: 12 }, (_, i) => ({ ticket: `t-${i + 1}`, title: `Blocker ${i + 1}`, state: "open", tickets: 1, total_secs: 7200, sole_secs: 3600 }));
  page.run(`data["rounds?days=7"] = { ...data["rounds?days=7"], blocked: ${JSON.stringify(rows)}, blocked_from: ${now - 864e5} }`);
  page.run("renderPane()");
  const ten = page.el("#thread").innerHTML;
  assert.match(ten, /<h3>Blocked on a ticket, last 7 days \(since [^)]+\)<\/h3><table id="blocked-rows"><thead><tr><th>Blocking ticket<\/th><th>State<\/th><th>Tickets<\/th><th>Total<\/th><th>Only blocker \(upper bound\)<\/th><\/tr><\/thead>/);
  assert.match(ten, /<tr><td><a href="#system\/t\/t-1">t-1<\/a> Blocker 1<\/td><td>open<\/td><td>1<\/td><td>2\.0 h<\/td><td>1\.0 h<\/td><\/tr>/);
  assert.match(ten, /Blocker 10</);
  assert.doesNotMatch(ten, /Blocker 11</);
  assert.match(ten, /<button type="button" data-blocked-all aria-controls="blocked-rows" aria-expanded="false">Show all 12<\/button>/);
  await page.click({ dataset: { blockedAll: "" } });
  const all = page.el("#thread").innerHTML;
  assert.match(all, /Blocker 12</);
  assert.match(all, /aria-expanded="true">Show fewer<\/button>/);
  await page.click({ dataset: { blockedAll: "" } });
  assert.doesNotMatch(page.el("#thread").innerHTML, /Blocker 11</);
  // A poll rewrites the pane while the button has focus: focus goes back to the new button.
  page.document.activeElement = { dataset: { blockedAll: "" } };
  page.run("renderPane()");
  assert.equal(page.el('[data-blocked-all=""]').focused, 1);
});

test("System shows unassisted merges, parks by reason and wait conditions over the last 7 days", async () => {
  // The clock is fixed at the window's start plus 7 days, so the fixture's `waits_from` is exactly the window's start.
  const now = 90400000 + 7 * 864e5;
  const page = boot({ fixtures: false, fetch: live([]), hash: "#system", wide: true, now });
  await settle();
  const html = page.el("#thread").innerHTML;
  assert.match(html, /<h3>Merged with no help, last 7 days: 2 of 3<\/h3>/);
  assert.match(html, /<h3>Parks, last 7 days<\/h3><table><thead><tr><th>Reason<\/th><th>Parks<\/th><th>Median<\/th><th>90th percentile<\/th><th>Repeated<\/th><\/tr><\/thead>/);
  assert.match(html, /<td>ci failed<\/td><td>1<\/td><td>20 min<\/td><td>20 min<\/td><td>0%<\/td>/);
  assert.match(html, /<h3>Wait conditions, last 7 days<\/h3><table>/);
  assert.match(html, /<td>host:box<\/td><td>1<\/td><td>15 min<\/td><td>2<\/td>/);
  assert.doesNotMatch(html, /Wait conditions, last 7 days \(since/);
  // Empty lists say so; a record that starts inside the window says since when.
  page.run(`data["rounds?days=7"] = { ...data["rounds?days=7"], parks: [], waits: [], waits_from: ${now - 864e5}, unassisted: { count: 0, total: 1 } }`);
  const empty = page.run("systemHtml(data.system)");
  assert.match(empty, /last 7 days: 0 of 1/);
  assert.match(empty, /<h3>Parks, last 7 days<\/h3><p>None\.<\/p>/);
  assert.match(empty, /<h3>Wait conditions, last 7 days \(since [^)]+\)<\/h3><p>None\.<\/p>/);
  page.run(`data["rounds?days=7"] = { ...data["rounds?days=7"], parks: [{ reason: "questions", count: 4, median_secs: 7200, p90_secs: 9000, repeat_share: 25 }] }`);
  assert.match(page.run("systemHtml(data.system)"), /<td>questions<\/td><td>4<\/td><td>2\.0 h<\/td><td>2\.5 h<\/td><td>25%<\/td>/);
});

test("the ticket's review lists each finding with its cause and rounds", async () => {
  const page = boot({ fixtures: true, fetch: down });
  await tick();
  page.run(`state.open = { kind: "t", id: "t-44" }`);
  const html = page.run(`ticketView(${JSON.stringify(fixture("tickets/t-44.json"))}, [{ topics: [] }, { topics: [], next_before: null }])`);
  assert.match(html, /<li>src\/copy\.rs:17: the selection ends one cell short <span class="meta">implementation · found in the first review · closed in round 1<\/span><\/li>/);
  assert.match(html, /<li>docs\/copy\.md does not say whether a copy keeps trailing spaces <span class="meta">spec gap · found in round 1 · open<\/span><\/li>/);
  // The fix-round count is its own sentence, apart from review.round (the first review is round 1): t-44 has one fix round.
  assert.match(html, /Round 2\. 1 fix round so far\./);
  assert.match(page.run(`ticketView(${JSON.stringify({ ...fixture("tickets/t-44.json"), rounds: 9 })}, [{ topics: [] }, { topics: [], next_before: null }])`), /9 fix rounds so far\./);
  const none = page.run(`ticketView(${JSON.stringify(fixture("tickets/t-41.json"))}, [{ topics: [] }, { topics: [], next_before: null }])`);
  assert.doesNotMatch(none, /class="findings"/);
});

/* ---------- the quote line (console-cards.md, A quoted post; P-781, t-289) ---------- */
const quoted = html => (html.match(/<button type="button" class="quote"[^>]*>[^<]*<\/button>/g) || []).map(b => b.replace(/^[^>]*>|<\/button>$/g, ""));
const Q = (id, sender, line) => ({ id, sender, line });

test("a quote line is drawn from quote alone, for a role's post and the owner's, unless it quotes the root or the post above", async () => {
  const page = await at("#w/fiber-cutover/topic/30");
  const t = { id: 60, posts: [
    post({ id: 60, kind: "note", sender: "owner", text: "Root note" }),
    post({ id: 61, headline: "First", text: "First", reply_to: 60 }),                 // role, no quote chosen
    post({ id: 62, headline: "Second", text: "Second", reply_to: 61 }),
    post({ id: 63, kind: "event", sender: "yardd", text: "flywheel added by design" }),
    post({ id: 64, headline: "Third", text: "Third", reply_to: 62 }),
    post({ id: 66, sender: "owner", text: "Mine", reply_to: 61 }),                    // owner, reply_to and no quote: nothing
    post({ id: 67, sender: "owner", text: "Mine too", reply_to: 60, quote: Q(60, "owner", "Root note") }),     // owner, the root
    post({ id: 68, sender: "owner", text: "Mine again", reply_to: 62, quote: Q(62, "design", "Second") }),     // owner, earlier
    post({ id: 69, kind: "event", sender: "yardd", text: "design copied in flywheel" }),
    post({ id: 70, sender: "owner", text: "Past the event", reply_to: 68, quote: Q(68, "owner", "Mine again") }), // above past an event
    post({ id: 73, headline: "Role quote earlier", text: "x", reply_to: 70, quote: Q(62, "design", "Second") }),
    post({ id: 74, headline: "Role quote root", text: "x", reply_to: 73, quote: Q(60, "owner", "Root note") }),
    post({ id: 75, headline: "Role quote above", text: "x", reply_to: 60, quote: Q(74, "design", "Role quote root") }),
    // A quote of a post this page has not loaded is drawn all the same, from quote alone.
    post({ id: 76, headline: "Long ago", text: "x", reply_to: 60, quote: Q(7, "flywheel", "Long ago <b>") }),
  ] };
  const html = id => page.run(`(() => { const t = ${JSON.stringify(t)}; return postHtml(t.posts.find(p => p.id === ${id}), threadCtx(t)); })()`);
  for (const id of [60, 61, 62, 64]) assert.deepEqual(quoted(html(id)), [], `post ${id} chose no quote`);
  assert.deepEqual(quoted(html(66)), [], "reply_to by itself draws nothing, the owner's too");
  assert.deepEqual(quoted(html(67)), [], "the root");
  assert.deepEqual(quoted(html(68)), ["Design: Second"], "the owner's quote of an earlier post");
  assert.deepEqual(quoted(html(70)), [], "an event line between does not make the post above an earlier one");
  assert.deepEqual(quoted(html(73)), ["Design: Second"], "a role's quote of an earlier post");
  assert.deepEqual(quoted(html(74)), [], "a role's quote of the root");
  assert.deepEqual(quoted(html(75)), [], "a role's quote of the post above");
  assert.deepEqual(quoted(html(76)), ["Flywheel: Long ago &lt;b&gt;"]);
  assert.match(html(76), /data-goquote="7"/);
  // A Direct conversation has no root: its first message quoted from further down keeps the quote; the post above does not.
  const d = { id: 80, work: null, members: ["owner", "design"], posts: [
    post({ id: 80, kind: "note", text: "Opening", headline: "Opening" }),
    post({ id: 81, sender: "owner", text: "Ok" }),
    post({ id: 82, sender: "owner", text: "Back to the start", reply_to: 80, quote: Q(80, "design", "Opening") }),
    post({ id: 83, sender: "owner", text: "And again", reply_to: 82, quote: Q(82, "owner", "Back to the start") }),
  ] };
  const dm = id => page.run(`(() => { const t = ${JSON.stringify(d)}; return postHtml(t.posts.find(p => p.id === ${id}), threadCtx(t)); })()`);
  assert.deepEqual(quoted(dm(82)), ["Design: Opening"], "in Direct the first message is quoted like any other");
  assert.deepEqual(quoted(dm(83)), []);
  // A question draws a quote its writer chose, as any post does (yard post --kind question --reply-to --quote).
  const qs = { id: 90, posts: [
    post({ id: 90, kind: "note", sender: "owner", text: "Root note" }),
    post({ id: 91, headline: "First", text: "First", reply_to: 90 }),
    post({ id: 92, headline: "Second", text: "Second", reply_to: 91 }),
    post({ id: 93, kind: "question", headline: "Which?", text: "Which?", reply_to: 92, quote: Q(91, "design", "First") }),
  ] };
  assert.deepEqual(quoted(page.run(`(() => { const t = ${JSON.stringify(qs)}; return postHtml(t.posts.find(p => p.id === 93), threadCtx(t)); })()`)), ["Design: First"], "a question's chosen quote of an earlier post");
  assert.match(dm(80), /class="pb" data-replyto="80"/, "in Direct the first message keeps Reply");
});

test("a reply made with the passage Quote control draws its > passage and no quote line; one made with Reply draws the line (D-289-1)", async () => {
  const page = await at("#w/fiber-cutover/topic/30");
  const t = { id: 60, posts: [
    post({ id: 60, kind: "note", sender: "owner", text: "Root note" }),
    post({ id: 61, headline: "First", text: "The box is ready.\nThe queue is not.", reply_to: 60 }),
    post({ id: 62, headline: "Second", text: "Second", reply_to: 61 }),
    post({ id: 63, sender: "owner", text: "> The queue is not.\n\nWhy not?", reply_to: 61, quote: Q(61, "design", "First") }),
    post({ id: 64, sender: "owner", text: "Why not?\n\n> The queue is not.", reply_to: 61, quote: Q(61, "design", "First") }),
  ] };
  const html = id => page.run(`(() => { const t = ${JSON.stringify(t)}; return postHtml(t.posts.find(p => p.id === ${id}), threadCtx(t)); })()`);
  assert.deepEqual(quoted(html(63)), [], "the passage is the quote the reader sees");
  assert.match(html(63), /<blockquote>\s*<p>The queue is not\.<\/p>\s*<\/blockquote>/);
  assert.deepEqual(quoted(html(64)), ["Design: First"], "a body that does not begin with a > block draws the line");
});

test("the fixtures draw a quote row only for a quote of an earlier post that is not the root", async () => {
  const quoteOf = (hash, id) => at(hash).then(page => {
    const m = new RegExp(`<article[^>]*id="post-${id}"[^]*?</article>`).exec(page.el("#thread").innerHTML);
    assert.ok(m, `post ${id} is drawn`);
    return quoted(m[0]);
  });
  assert.equal(fixture("threads/75.json").posts.find(p => p.id === 77).quote.id, 75, "the fixture's reply quotes the root");
  assert.deepEqual(await quoteOf("#needs/topic/75", 77), [], "a quote of the root");
  assert.equal(fixture("threads/10.json").posts.find(p => p.id === 13).quote.id, 12, "the fixture's reply quotes the post above");
  assert.deepEqual(await quoteOf("#needs/topic/10", 13), [], "a quote of the post directly above");
  assert.deepEqual(await quoteOf("#w/fiber-cutover/topic/30", 38), ["Flywheel: The box can take the queue, but it has 2 workers to the Mac&#39;s 6, so merges would be about a third slower."], "the owner's quote of an earlier post");
  assert.deepEqual(await quoteOf("#w/fiber-cutover/topic/30", 37), ["Flywheel: The box can take the queue, but it has 2 workers to the Mac&#39;s 6, so merges would be about a third slower."], "a role's quote of an earlier post");
});

test("a press on a quote line lands on the quoted post and marks it, and asks nothing of yardd", async () => {
  const fetched = [], base = live([]);
  const page = boot({ fixtures: false, wide: true, hash: "#w/fiber-cutover/topic/30", fetch: async (u, o) => { fetched.push(String(u)); return base(u, o); } });
  await settle();
  let went = null;
  page.el("#post-32").scrollIntoView = o => { went = o; };
  fetched.length = 0;
  await page.click({ dataset: { goquote: "32" } });
  await settle();
  assert.deepEqual(JSON.parse(JSON.stringify(went)), { block: "center" }, "it lands on the post");
  assert.equal(page.run("state.marked && state.marked.id"), 32, "and marks it");
  assert.equal(page.ctx.location.hash, "#w/fiber-cutover/topic/30", "the thread stays open");
  assert.ok(!fetched.some(u => /topics\/32|before=/.test(u)), "nothing is fetched for it");
  assert.equal(page.run("state.jump"), null);
});

/* Direct with coordinator: the newest page holds threads 90 and 91; thread 5, a page further back, holds post 9, which
   quotes post 7 as `yard post --quote` stores it. `direct(before, ok)` answers each Direct request. */
function olderDirect(direct, hash = "#dm/coordinator/topic/5") {
  const mk = id => ({ ...fixture("direct/coordinator.json").topics[0], id, title: `thread ${id}` });
  const pageOf = before => before === "90" ? { role: "coordinator", topics: [mk(5), mk(6)], next_before: null }
    : { role: "coordinator", topics: [mk(90), mk(91)], next_before: 90 };
  const five = { ...fixture("threads/90.json"), id: 5, posts: [
    post({ id: 5, kind: "note", sender: "owner", text: "When does the queue move?" }),
    post({ id: 7, sender: "coordinator", headline: "The queue moves on Monday", text: "The queue moves on Monday", reply_to: 5 }),
    post({ id: 8, sender: "owner", text: "And the box?", reply_to: 5 }),
    post({ id: 9, sender: "coordinator", headline: "As I said, Monday", text: "As I said, Monday", reply_to: 8, quote: Q(7, "coordinator", "The queue moves on Monday") }),
  ] };
  const fetched = [], base = live([]);
  const fetch = async (u, o) => {
    u = String(u); fetched.push(u.replace("https://yard.example/", ""));
    const d = /direct\/coordinator(?:\?before=(\d+))?$/.exec(u);
    if (d) return direct(d[1], () => ({ ok: true, status: 200, text: async () => JSON.stringify(pageOf(d[1])) }));
    if (/api\/topics\/5$/.test(u)) return { ok: true, status: 200, text: async () => JSON.stringify(five) };
    return base(u, o);
  };
  return { fetched, page: boot({ fixtures: false, wide: true, hash, fetch }) };
}
const rowIds = page => JSON.parse(page.run("JSON.stringify(chatTopics(data['direct/coordinator']).map(t => t.id))"));
const older90 = fetched => fetched.filter(u => u === "api/direct/coordinator?before=90").length;

test("a quote in a Direct thread outside the first page lands on the post and loads back to the thread's row", async () => {
  const { page, fetched } = olderDirect(async (before, ok) => ok());
  await settle();
  assert.deepEqual(quoted(page.el("#thread").innerHTML), ["Coordinator: The queue moves on Monday"], "drawn from quote alone");
  assert.deepEqual(rowIds(page), [90, 91], "the thread's row is not loaded yet");
  let went = 0;
  page.el("#post-7").scrollIntoView = () => { went++; };
  fetched.length = 0;
  await page.click({ dataset: { goquote: "7" } });
  await settle(); await tick(); await settle();
  assert.equal(went, 1, "it lands on the post");
  assert.equal(page.run("state.marked && state.marked.id"), 7);
  assert.equal(page.ctx.location.hash, "#dm/coordinator/topic/5", "in the thread already open");
  assert.ok(!fetched.some(u => /topics\/7/.test(u)), "no thread is fetched for it");
  assert.equal(older90(fetched), 1, "the older page of Direct is loaded");
  assert.deepEqual(rowIds(page), [5, 6, 90, 91], "and the thread's row is among the rows");
  assert.match(page.el("#list").innerHTML, /data-id="5"/, "the list beside the thread draws it");
  page.go("#dm/coordinator");
  await settle();
  assert.match(page.el("#chat-posts").innerHTML, /data-id="5"/, "Back finds it");
});

test("two quick presses on a quote fetch Direct's older page once and add its rows once", async () => {
  let release;
  const held = new Promise(r => { release = r; });
  const { page, fetched } = olderDirect(async (before, ok) => { if (before === "90") await held; return ok(); });
  await settle();
  await page.click({ dataset: { goquote: "7" } });
  await page.click({ dataset: { goquote: "7" } });
  release();
  await settle(); await tick(); await settle();
  assert.equal(older90(fetched), 1);
  assert.deepEqual(rowIds(page), [5, 6, 90, 91], "each row once");
  assert.equal(page.run("chatOlder.next"), null);
});

test("a poll's re-read of Direct's older pages waits for a quote's load and never puts back an older snapshot", async () => {
  let release, hold = true;
  const { page, fetched } = olderDirect(async (before, ok) => { if (before === "90" && hold) { hold = false; await new Promise(r => { release = r; }); } return ok(); });
  await settle();
  await page.click({ dataset: { goquote: "7" } });
  await tick();
  // A poll while the page is still loading: its re-read takes its turn after the load, from what the load left.
  const polled = page.run("refresh()");
  release();
  await polled; await settle(); await tick(); await settle();
  assert.deepEqual(rowIds(page), [5, 6, 90, 91], "the loaded page stays");
  assert.equal(page.run("chatOlder.next"), null);
  await page.run("refresh()"); await settle();
  assert.deepEqual(rowIds(page), [5, 6, 90, 91], "and the next poll keeps it");
  assert.ok(older90(fetched) >= 2, "the poll re-read the older page");
});

test("Back while a quote's older Direct page loads draws the rows once it comes", async () => {
  let release;
  const held = new Promise(r => { release = r; });
  const { page } = olderDirect(async (before, ok) => { if (before === "90") await held; return ok(); });
  await settle();
  await page.click({ dataset: { goquote: "7" } });
  await tick();
  await page.click({ dataset: { back: "" } });
  page.go(page.ctx.location.hash);   // the browser's hashchange
  await tick();   // not settle: a poll now waits its turn behind the held load
  assert.equal(page.run("state.open"), null, "the list is open");
  assert.doesNotMatch(page.el("#chat-posts").innerHTML, /data-id="5"/, "not loaded yet");
  release();
  await settle(); await tick(); await settle();
  assert.deepEqual(rowIds(page), [5, 6, 90, 91]);
  assert.match(page.el("#chat-posts").innerHTML, /data-id="5"/, "the list is drawn again with the page");
});

test("a quote's load for a view left before it came is dropped", async () => {
  let release;
  const held = new Promise(r => { release = r; });
  const { page } = olderDirect(async (before, ok) => { if (before === "90") await held; return ok(); });
  await settle();
  await page.click({ dataset: { goquote: "7" } });
  await tick();
  page.go("#needs");
  await settle();   // the new view's poll does not wait behind the held load
  release();
  await settle(); await tick(); await settle();
  assert.deepEqual(JSON.parse(page.run("JSON.stringify(chatOlder.topics.map(t => t.id))")), [], "nothing from Direct is kept for another view");
});

test("a poll queued behind a load for a view left is dropped when the owner returns, and runs nothing", async () => {
  let release, hold = true;
  const { page, fetched } = olderDirect(async (before, ok) => { if (before === "90" && hold) { hold = false; await new Promise(r => { release = r; }); } return ok(); });
  await settle();
  await page.click({ dataset: { goquote: "7" } });   // the old view's load of the page before, held
  await tick();
  const stale = page.run("syncChatOlder()");   // its poll's re-read takes a turn behind the load
  page.go("#needs");
  await settle();
  page.go("#dm/coordinator/topic/5");
  await settle();
  await page.click({ dataset: { goquote: "7" } });
  await settle(); await tick(); await settle();
  const before = older90(fetched);
  assert.deepEqual(rowIds(page), [5, 6, 90, 91], "the current view loaded its page");
  release();
  await stale; await settle(); await tick(); await settle();
  assert.equal(older90(fetched), before, "the old view's queued poll read nothing");
  assert.deepEqual(rowIds(page), [5, 6, 90, 91]);
  assert.equal(page.run("chatOlder.next"), null);
});

test("a quote pressed while the Direct list failed to load loads the thread's row once a poll brings the list", async () => {
  let up = false;
  const { page } = olderDirect(async (before, ok) => up ? ok() : { ok: false, status: 500, text: async () => "" });
  await settle();
  assert.equal(page.run("data['direct/coordinator']"), undefined, "the list failed");
  let went = 0;
  page.el("#post-7").scrollIntoView = () => { went++; };
  await page.click({ dataset: { goquote: "7" } });
  await settle();
  assert.equal(went, 1, "it lands on the post all the same");
  up = true;
  await page.run("refresh()"); await settle(); await tick(); await settle();
  assert.deepEqual(rowIds(page), [5, 6, 90, 91], "the next poll loads the row back");
  assert.equal(page.run("chatOlder.want"), null);
});

test("a thread's root has no Reply, in the button or the menu; every other post keeps it", async () => {
  const page = await at("#needs/topic/10");
  const html = page.el("#thread").innerHTML;
  assert.doesNotMatch(html, /data-replyto="10"/, "the root has no Reply button");
  assert.match(html, /id="post-10"[^>]*aria-label="You, [^"]*\. Menu key for Copy text and Copy link"/);
  for (const id of [12, 13, 14, 15, 16]) assert.match(html, new RegExp(`class="pb" data-replyto="${id}"`), `post ${id} keeps Reply`);
  assert.ok(page.run(`postSheet(10)`));
  assert.doesNotMatch(page.el("#sheet-body").innerHTML, /data-replyto/, "the root's menu has no Reply");
  assert.match(page.el("#sheet-body").innerHTML, /data-copy="10"/, "the root's menu keeps Copy text");
  page.run(`$("#sheet").close()`);
  assert.ok(page.run(`postSheet(12)`));
  assert.match(page.el("#sheet-body").innerHTML, /data-replyto="12"/, "another post's menu keeps Reply");
});

/* ---------- Console 28: the thread and its rows on the phone ---------- */
async function phoneAt(hash, posts) {
  const page = boot({ fixtures: false, fetch: live(posts), hash, wide: false, touch: true });
  await settle();
  return page;
}
const phoneCss = () => { const css = fs.readFileSync(path.join(__dirname, "app.css"), "utf8"); return [css.slice(0, css.indexOf("@media (max-width: 899px)")), css.slice(css.indexOf("@media (max-width: 899px)"))]; };

test("⋯ opens Rename, Move, Mute and Done at 390px and 1280px, and each works; under 900px the sheet starts with the place and the members", async () => {
  const [wideCss, phone] = phoneCss();
  assert.match(phone, /\.thread > header \.place, \.thread > header \.sep, \.thread > header \.people \{ display: none; \}/, "under 900px the bar holds no place or members");
  assert.match(wideCss, /\.swipe, \.rowmenu \{ display: none; \}/);
  const hidden = [...fs.readFileSync(path.join(__dirname, "app.css"), "utf8").matchAll(/([^{}]+)\{[^}]*display: none/g)].flatMap(m => m[1].split(",").map(x => x.trim()));
  assert.ok(!hidden.includes(".more") && !hidden.some(x => /\.dots/.test(x)), "no rule hides ⋯, nor every .more: the detail's \"Show the detail\" label is one");
  for (const wide of [false, true]) {
  const posts = [];
  const page = wide ? await liveAt("#needs/topic/10", posts) : await phoneAt("#needs/topic/10", posts);
  const head = page.el("#thread").innerHTML.match(/<header class="one">[\s\S]*?<\/header>/)[0];
  assert.match(head, /<button type="button" class="ico dots" data-more="10" aria-haspopup="dialog" aria-label="Thread actions" title="Thread actions"><span aria-hidden="true">⋯<\/span><\/button>/);
  assert.doesNotMatch(head, /data-rename=|data-move=|data-mute=|data-archive=|data-done=|>More</, "the bar has one control for the thread's actions");
  const more = async () => { await page.click({ dataset: { more: "10" } }); assert.equal(page.el("#sheet").open, true); return page.el("#sheet-body").innerHTML; };
  const sheet = await more();
  const actions = [...sheet.matchAll(/<button [^>]*>([\s\S]*?)<\/button>/g)].map(m => m[1].replace(/<[^>]+>/g, "").replace("✓", "").trim());
  assert.deepEqual(actions, ["Rename", "Move", "Summarise", "Mute", "Done", "Your picture", "Cancel"]);   // the owner's picture is a sixth entry (Amendment 2026-12-05 (6))
  if (wide) assert.match(sheet, /^<h3 id="sheet-title">/, "from 900px the bar names the place and the members");
  else assert.match(sheet, /^<p class="where sheetplace"><a class="place" href="#w\/identities" data-place>Identities<\/a><\/p><p class="where">You, Surveyor, Design, Switchyard, Flywheel and Coordinator<\/p><h3 id="sheet-title">/, "under 900px the sheet's first lines are the place, as a link, and the members");
  if (!wide) { await page.click({ dataset: { place: "" } }); assert.equal(page.el("#sheet").open, false, "the place's link closes the sheet on its way"); }
  // Rename: a sheet with the title, sent as one line.
  await page.click({ dataset: { rename: "10" } });
  assert.match(page.el("#sheet-body").innerHTML, /<label for="rn-title">Title<\/label><input type="text" id="rn-title" value="Touch ID/);
  page.el("#rn-title").value = "  ";
  await page.click({ dataset: { sheet: "ok" }, disabled: false });
  assert.deepEqual(posts, [], "an empty title is not sent");
  page.el("#rn-title").value = "x".repeat(121);
  await page.click({ dataset: { sheet: "ok" }, disabled: false });
  assert.deepEqual(posts, [], "a title over 120 bytes is not sent");
  page.el("#rn-title").value = "  Touch only at sign-in ";
  await page.click({ dataset: { sheet: "ok" }, disabled: false });
  assert.deepEqual(posts.splice(0), [["api/topics/10/title", { title: "Touch only at sign-in" }, false]]);
  // Move: the move sheet takes the More sheet's place.
  await more();
  await page.click({ dataset: { move: "10" } });
  assert.match(page.el("#sheet-body").innerHTML, /Move to a channel/);
  page.el('input[name="pick"]:checked').value = "eval";
  await page.click({ dataset: { sheet: "ok" }, disabled: false });
  assert.deepEqual(posts.splice(0), [["api/topics/10/place", { work: "eval" }, false]]);
  // Summarise: one press sends the write and shows the summary; the sheet closes and now offers to hide it.
  await more();
  await page.click({ dataset: { sum: "10" } });
  assert.equal(page.el("#sheet").open, false);
  assert.deepEqual(posts.splice(0), [["api/topics/10/summary", {}, false]]);
  assert.match(await more(), /data-sum="10">Hide summary<\/button>/);
  await page.click({ dataset: { sum: "10" } });
  assert.deepEqual(posts.splice(0), [], "hiding sends nothing");
  // Mute and Done: one press each, and the sheet closes.
  for (const [ds, want] of [[{ mute: "10", muted: "false" }, ["api/topics/10/mute", { muted: true }, false]], [{ done: "10" }, ["api/topics/10/close", {}, false]]]) {
    await more();
    await page.click({ dataset: ds });
    assert.equal(page.el("#sheet").open, false, JSON.stringify(ds));
    assert.deepEqual(posts.splice(0), [want]);
  }
  // Done leaves no foot line with Undo (Amendment 2026-12-08 (22)).
  await more();
  await page.click({ dataset: { done: "10" } });
  posts.splice(0);
  assert.doesNotMatch(page.el("#toast").innerHTML, /Undo|data-undo/);
  }
});

test("answer buttons are in the question's card and nothing is pinned above the reply box; an answered card shows the answer", async () => {
  const page = await phoneAt("#needs/topic/10", []);
  const html = page.el("#thread").innerHTML, card = html.match(/<section class="question[\s\S]*?<\/section>/)[0];
  assert.match(card, /<\/div><div class="picks" role="group" aria-label="Your answer"><button type="button" class="pick" data-pick="A" data-q="18"[\s\S]*data-pick="B" data-q="18"[\s\S]*<\/div><\/section>$/, "after the card's last line");
  const ctop = html.match(/<div class="ctop">([\s\S]*?)<\/div>\s*<div class="row">/)[1];
  assert.doesNotMatch(ctop, /data-pick|Answer/, "nothing above the reply box");
  await page.click({ dataset: { pick: "B", q: "18" } });
  assert.match(page.el("#posts").innerHTML, /data-pick="B" data-q="18" aria-pressed="true"/);
  assert.doesNotMatch(page.el(".ctop").innerHTML, /data-pick/);
  const phone = await phoneAt("#w/fiber-cutover/topic/30", []);
  await phone.click({ dataset: { unfold: "34" } });
  const answered = phone.el("#posts").innerHTML.match(/<section class="question[\s\S]*?<\/section>/)[0];
  assert.match(answered, /<p class="answered"><b>Switchyard's answer:<\/b> A, Move now with 2 workers<\/p>/);
  assert.doesNotMatch(answered, /data-pick/);
});

test("under 900px a row has no buttons of its own: it swipes right to Mute, and a long press gives it", async () => {
  const [wideCss, phone] = phoneCss();
  assert.match(phone, /\.rowacts \{ display: none; \}/, "no icon buttons on a row under 900px");
  assert.match(wideCss, /\.trow:hover \.rowacts, \.trow:focus-within \.rowacts \{ opacity: 1; \}/, "from 900px they show on hover and focus");
  const posts = [];
  const page = await phoneAt("#needs", posts);
  const row10 = page.el("#list").innerHTML.match(/<div class="trow[^"]*" data-row="10">[\s\S]*?<\/span><\/div>/)[0];
  assert.match(row10, /<span class="swipe" aria-hidden="true"><button type="button" class="sw mute" tabindex="-1" data-mute="10" data-muted="false">Mute<\/button><\/span>/);
  assert.doesNotMatch(row10, /data-done=/, "a row has no Done: not in its hover controls, not in its swipe");
  const row = id => { const t = { style: {} }; return { dataset: { row: String(id) }, offsetWidth: 390, querySelector: () => t, t }; };
  const swipe = (r, dx, dy = 0) => {
    const target = { closest: sel => sel === ".trow" ? r : null };
    page.fire("touchstart", { target, touches: [{ clientX: 200, clientY: 100 }] });
    const moves = [page.fire("touchmove", { target, touches: [{ clientX: 200 + dx / 2, clientY: 100 + dy / 2 }] }), page.fire("touchmove", { target, touches: [{ clientX: 200 + dx, clientY: 100 + dy }] })];
    return { moves, end: page.fire("touchend", { target }) };
  };
  // A full swipe right is Mute; Unmute on a muted row. A swipe left does nothing.
  swipe(row(10), -300); await settle();
  swipe(row(10), 300); await settle();
  swipe(row(75), 300); await settle();
  assert.deepEqual(posts.splice(0), [["api/topics/10/mute", { muted: true }, false], ["api/topics/75/mute", { muted: false }, false]]);
  // A shorter swipe uncovers the action and does nothing yet; the uncovered button does it.
  const r = row(10), s = swipe(r, 80);
  assert.equal(r.dataset.swiped, "mute");
  assert.equal(r.t.style.transform, "translateX(96px)");
  assert.ok(s.moves[1].prevented && s.end.prevented, "a sideways swipe neither scrolls nor opens the thread");
  assert.deepEqual(posts, []);
  await page.click({ dataset: { mute: "10", muted: "false" } });
  assert.deepEqual(posts.splice(0), [["api/topics/10/mute", { muted: true }, false]]);
  const left = row(10); swipe(left, -80);
  assert.equal(left.dataset.swiped, undefined, "a short swipe left uncovers nothing");
  // A mostly vertical move is a scroll.
  const v = row(10), vs = swipe(v, 20, 120);
  assert.equal(v.dataset.swiped, undefined);
  assert.ok(!vs.moves[1].prevented && !vs.end.prevented);
  assert.deepEqual(posts, []);
  // Under 900px the row's actions are also one button a keyboard or screen reader reaches; it opens the same sheet.
  assert.match(row10, /<button type="button" class="rowmenu" data-rowmenu="10" aria-haspopup="dialog">Actions for [^<]+<\/button><span class="swipe"/);
  assert.match(phone, /\.rowmenu \{ display: block;[^}]*clip-path: inset\(50%\);/, "clipped away, not display: none, so it can take focus");
  assert.match(phone, /\.rowmenu:focus \{[^}]*clip-path: none;/, "and drawn while it has focus");
  await page.click({ dataset: { rowmenu: "10" } });
  assert.equal(page.el("#sheet").open, true);
  page.el("#sheet").close();
  // A phone that interrupts a swipe puts the row back where it was.
  const cancelled = row(10), cs = { closest: sel => sel === ".trow" ? cancelled : null };
  page.fire("touchstart", { target: cs, touches: [{ clientX: 200, clientY: 100 }] });
  page.fire("touchmove", { target: cs, touches: [{ clientX: 250, clientY: 100 }] });
  page.fire("touchmove", { target: cs, touches: [{ clientX: 300, clientY: 100 }] });
  assert.equal(cancelled.t.style.transform, "translateX(100px)");
  page.fire("touchcancel", {});
  assert.equal(cancelled.t.style.transform, "", "no stray offset");
  assert.equal(cancelled.dataset.swiped, undefined);
  // A long press opens the action as a sheet, and the lifted finger opens nothing.
  page.run("SWIPE.hold = 1");
  const target = { closest: sel => sel === ".trow" ? row(10) : null };
  const timers = [], realSet = page.ctx.setTimeout;
  page.ctx.setTimeout = (f, ms) => { timers.push([f, ms]); return timers.length; };
  page.fire("touchstart", { target, touches: [{ clientX: 200, clientY: 100 }] });
  page.ctx.setTimeout = realSet;
  assert.equal(page.el("#sheet").open, false, "nothing opens before the hold time");
  timers.find(([, ms]) => ms === 1)[0]();   // the hold timer, run by hand
  assert.equal(page.el("#sheet").open, true);
  assert.match(page.el("#sheet-body").innerHTML, /data-mute="10" data-muted="false">Mute<\/button>/);
  assert.doesNotMatch(page.el("#sheet-body").innerHTML, /data-done=/);
  assert.ok(page.fire("touchend", { target }).prevented);
  await page.click({ dataset: { mute: "10", muted: "false" } });
  assert.equal(page.el("#sheet").open, false);
  assert.deepEqual(posts.splice(0), [["api/topics/10/mute", { muted: true }, false]]);
});

/* ---------- the box: @ and # name where a message goes (Amendment 2026-12-07 (17), ticket 53) ---------- */
test("no box has a role control or a chip: a reply, a new thread and Direct hold the text and Send", async () => {
  for (const [hash, holder] of [["#needs/topic/10", "Message, or @ a role"], ["#general/new/thread", "Message, # a channel, or @ a role"], ["#dm/coordinator", "Message, or @ a role"]]) {
    const page = await liveAt(hash, []);
    const html = page.el("#thread").innerHTML, form = html.slice(html.indexOf('<form class="composer"'));
    assert.ok(form.startsWith("<form"), hash);
    assert.doesNotMatch(form, /data-menu=|class="chips?|class="pick|aria-haspopup|data-ntrole|data-ntwork|data-untag/, hash);
    assert.deepEqual([...form.matchAll(/<button[^>]*>([^<]*)</g)].map(m => m[1]).filter(Boolean), ["New messages", "Send"].slice(hash.includes("new") ? 1 : 0), hash);
    assert.match(form, new RegExp(`placeholder="${holder}"`), hash);
  }
  assert.doesNotMatch(src, /roleChip|data-menu|data-ntrole|data-ntwork|class="chip/);
});

/* Each way of reaching the panel's rows: Enter on the marked row from the keyboard, or a press on a phone. */
const picker = {
  async keyboard(page, ta, kind, name) {
    const at = rowsOf(page).indexOf(kind === "general" ? "" : name);
    assert.ok(at >= 0, `${name} is listed: ${rowsOf(page)}`);
    page.document.activeElement = ta;
    for (let i = 0; i < at; i++) assert.ok(page.key("ArrowDown").prevented);
    assert.match(panelOf(page), new RegExp(`class="tagit marked" data-(tag|chan)="${kind === "general" ? "" : name}"`));
    const e = page.key("Enter");
    assert.ok(e.prevented, "Enter picks; it does not send");
  },
  async touch(page, ta, kind, name) {
    await page.click({ dataset: kind === "tag" ? { tag: name } : kind === "cc" ? { cc: name } : { chan: kind === "general" ? "" : name } });
  }
};
const sentBy = async (page, posts, id) => { await page.click({ dataset: { send: String(id) }, disabled: false }); return posts.splice(0).map(p => p[1]); };

for (const how of ["keyboard", "touch"]) {
  const open = async (hash, id) => {
    const posts = [];
    const page = await liveAt(hash, posts, undefined, { touch: how === "touch" });
    return { page, posts, ta: boxNow(page, id) };
  };
  test(`@ by ${how}: letters narrow the panel, a pick writes @name and closes it, and the reply tags that role`, async () => {
    const { page, posts, ta } = await open("#needs/topic/10", 10);
    typeIn(page, ta, "Over to ");
    assert.equal(page.run("state.panel"), null);
    typeIn(page, ta, "@");
    assert.deepEqual(rowsOf(page), ["surveyor", "flywheel", "switchyard", "coordinator", "design"], "every role, at once");
    typeIn(page, ta, "s");
    assert.deepEqual(rowsOf(page), ["surveyor", "switchyard", "design"]);
    typeIn(page, ta, "w");
    assert.deepEqual(rowsOf(page), ["switchyard"]);
    editTo(page, ta, "Over to @d");
    assert.deepEqual(rowsOf(page), ["switchyard", "coordinator", "design"], "deleting a letter widens it again");
    await picker[how](page, ta, "tag", "design");
    assert.equal(ta.value, "Over to @design ");
    assert.equal(page.run("state.panel"), null);
    typeIn(page, ta, "please");
    assert.deepEqual(await sentBy(page, posts, 10), [{ text: "Over to @design please", reply_to: null, tags: ["design"], cc: [] }]);
  });

  test(`@ by ${how}: Escape picks nothing; two @ name two roles; a whole name and a space is a pick`, async () => {
    const { page, posts, ta } = await open("#needs/topic/10", 10);
    typeIn(page, ta, "@");
    page.document.activeElement = ta;
    page.key("Escape");
    assert.equal(page.run("state.panel"), null, "Escape closes the panel");
    assert.equal(page.run("state.open.id"), "10", "and only the panel");
    typeIn(page, ta, "surveyor and ");
    typeIn(page, ta, "@");
    await picker[how](page, ta, "tag", "design");
    typeIn(page, ta, "and @");
    assert.match(panelOf(page), /aria-label="Roles"/, "a second @ opens the panel again");
    await picker[how](page, ta, "tag", "flywheel");
    typeIn(page, ta, "and @coordinator ");
    assert.equal(page.run("state.panel"), null, "the whole name and a space pick it and close the panel");
    typeIn(page, ta, "and @ ");
    assert.equal(page.run("state.panel"), null, "a space straight after the @ closes it");
    typeIn(page, ta, "x");
    assert.deepEqual(await sentBy(page, posts, 10), [{ text: "@surveyor and @design and @flywheel and @coordinator and @ x", reply_to: null, tags: ["design", "flywheel", "coordinator"], cc: [] }],
      "@surveyor typed after Escape is plain text");
  });

  test(`@ by ${how}: a pasted name tags nobody; a picked name deleted or changed tags nobody, and one kept through other edits does`, async () => {
    const { page, posts, ta } = await open("#needs/topic/10", 10);
    editTo(page, ta, "Ask @surveyor ");
    assert.equal(page.run("state.panel"), null, "a paste opens nothing");
    typeIn(page, ta, "and @");
    await picker[how](page, ta, "tag", "design");
    typeIn(page, ta, "now");
    editTo(page, ta, "Please ask " + ta.value.slice(4), "Please ask ".length);   // an edit before the name
    editTo(page, ta, ta.value + ", today");               // and one after it
    assert.equal(ta.value, "Please ask @surveyor and @design now, today");
    assert.deepEqual(await sentBy(page, posts, 10), [{ text: "Please ask @surveyor and @design now, today", reply_to: null, tags: ["design"], cc: [] }]);
    // Each edit leaves the caret where it ends, as a browser does, so only the edit itself can take the pick away.
    const at = (v, from, to) => [v.replace(from, to), v.indexOf(from) + to.length];
    for (const [what, edit] of [["deleted", v => at(v, "@design ", "")], ["changed", v => at(v, "@design", "@designer")], ["cut short", v => at(v, "@design", "@desig")]]) {
      typeIn(page, boxNow(page, 10), "Hi @");
      await picker[how](page, page.el("#reply-text"), "tag", "design");
      typeIn(page, page.el("#reply-text"), "there");
      editTo(page, page.el("#reply-text"), ...edit(page.el("#reply-text").value));
      assert.deepEqual((await sentBy(page, posts, 10)).map(b => b.tags), [[]], what);
    }
  });

  test(`Copy by ${how}: a row's Copy writes cc @name and sends the role in cc, not tags; picking it the other way replaces the first`, async () => {
    const { page, posts, ta } = await open("#needs/topic/10", 10);
    typeIn(page, ta, "@");
    if (how === "keyboard") page.key("ArrowDown");
    await page.click({ dataset: { cc: "design" } });   // Copy is a button of its own, reached by Tab from the row
    assert.equal(ta.value, "cc @design ");
    assert.equal(page.run("state.panel"), null);
    typeIn(page, ta, "fyi");
    assert.deepEqual(await sentBy(page, posts, 10), [{ text: "cc @design fyi", reply_to: null, tags: [], cc: ["design"] }]);
    // Tagged, then copied: copied only, and the @design goes.
    typeIn(page, boxNow(page, 10), "@");
    await picker[how](page, page.el("#reply-text"), "tag", "design");
    typeIn(page, page.el("#reply-text"), "look, @");
    await page.click({ dataset: { cc: "design" } });
    assert.equal(page.el("#reply-text").value, "look, cc @design ");
    assert.deepEqual((await sentBy(page, posts, 10)).map(b => [b.tags, b.cc]), [[[], ["design"]]]);
    // Copied, then tagged: tagged only.
    typeIn(page, boxNow(page, 10), "@");
    await page.click({ dataset: { cc: "flywheel" } });
    typeIn(page, page.el("#reply-text"), "and @");
    await picker[how](page, page.el("#reply-text"), "tag", "flywheel");
    assert.equal(page.el("#reply-text").value, "and @flywheel ");
    assert.deepEqual((await sentBy(page, posts, 10)).map(b => [b.tags, b.cc]), [[["flywheel"], []]]);
  });

  test(`# by ${how}: a new thread's # opens the channels; a hidden one shows only once letters are typed; a second pick replaces the first; # in a reply opens nothing`, async () => {
    const { page, posts, ta } = await open("#needs/new/thread", "new");
    assert.equal(ta.value, "", "from home a new thread opens empty");
    page.run(`data.nav.works.push({ slug: "old-thing", name: "Old thing", kind: "work", hidden: true })`);
    typeIn(page, ta, "#");
    assert.match(panelOf(page), /aria-label="Channels"/);
    assert.deepEqual(rowsOf(page), ["eval", "identities", "fiber-cutover", "release-notes", "flaky-tests", ""], "current pieces of work and streams, then General");
    typeIn(page, ta, "o");
    assert.deepEqual(rowsOf(page), ["fiber-cutover", "release-notes", "old-thing"], "letters match hidden channels too, after the rest");
    assert.match(panelOf(page), /Old thing, hidden/);
    typeIn(page, ta, "ld");
    await picker[how](page, ta, "work", "old-thing");
    assert.equal(ta.value, "#old-thing ");
    typeIn(page, ta, "Two places? #");
    await picker[how](page, ta, "work", "eval");
    assert.equal(ta.value, "Two places? #eval ", "one channel: the second pick replaces the first and its text");
    typeIn(page, ta, "No.");
    assert.deepEqual(await sentBy(page, posts, "new"), [{ text: "Two places? #eval No.", work: "eval", to: null, tags: [], cc: [], continues: null }]);
    page.go("needs/topic/10"); await settle();
    typeIn(page, boxNow(page, 10), "see #");
    assert.equal(page.run("state.panel"), null, "# in a reply is plain text");
    assert.doesNotMatch(panelOf(page), /picker/);
  });
}

test("a new thread opens with #<slug> picked in a channel, #general in General, @<role> on a role's page, and empty from home", async () => {
  const cases = [["#w/flaky-tests/new/thread", "#flaky-tests ", { work: "flaky-tests", to: null, tags: [], cc: [] }],
    ["#general/new/thread", "#general ", { work: null, to: null, tags: [], cc: [] }],
    ["#dm/design/new/thread", "@design ", { work: null, to: "design", tags: [], cc: [] }],
    ["#needs/new/thread", "", { work: null, to: null, tags: [], cc: [] }],
    ["#system/new/thread", "", { work: null, to: null, tags: [], cc: [] }]];
  for (const [hash, text, to] of cases) {
    const posts = [];
    const page = await liveAt(hash, posts);
    assert.equal(page.run(`draft.get("new")`), text, hash);
    assert.match(page.el("#thread").innerHTML, new RegExp(`<textarea[^>]*>${text}</textarea>`), hash);
    typeIn(page, boxNow(page, "new"), "Hello");
    assert.deepEqual(await sentBy(page, posts, "new"), [{ text: text + "Hello", ...to, continues: null }], hash);
  }
  // The picked name is ordinary text: deleting it unpicks it, and a draft of names only takes the new start.
  const posts = [];
  const page = await liveAt("#w/eval/new/thread", posts);
  editTo(page, boxNow(page, "new"), "Hello");
  assert.deepEqual((await sentBy(page, posts, "new")).map(b => b.work), [null]);
  page.go("w/identities"); await settle();
  page.go("w/identities/new/thread"); await settle();
  assert.equal(page.run(`draft.get("new")`), "#identities ");
  page.go("needs"); await settle();
  page.go("needs/new/thread"); await settle();
  assert.equal(page.run(`draft.get("new")`), "#identities ", "a draft of names only is kept, wherever it was started");
});

test("Continue on a role's page starts with @<role>, not the continued thread's piece of work; elsewhere it takes that work", async () => {
  const posts = [];
  const page = await liveAt("#dm/design", posts);
  page.run(`state.continues = { id: 80, title: "Sign-in page wording", work: "eval" }`);
  page.go("dm/design/new/thread"); await settle();
  assert.equal(page.run(`draft.get("new")`), "@design ");
  typeIn(page, boxNow(page, "new"), "Again");
  assert.deepEqual(await sentBy(page, posts, "new"), [{ text: "@design Again", work: null, to: "design", tags: [], cc: [], continues: 80 }]);
  page.go("needs"); await settle();
  page.run(`state.continues = { id: 80, title: "Sign-in page wording", work: "eval" }`);
  page.go("needs/new/thread"); await settle();
  assert.equal(page.run(`draft.get("new")`), "#eval ", "from home, the continued thread's piece of work");
});

test("a draft keeps its picked role and channel after leaving the thread and after a reload; the same names pasted do neither", async () => {
  const store = new Map(), posts = [];
  let page = await liveAt("#needs/new/thread", posts, undefined, { store });
  let ta = typeIn(page, boxNow(page, "new"), "#");
  await page.click({ dataset: { chan: "identities" } });
  typeIn(page, ta, "Can @");
  await page.click({ dataset: { tag: "design" } });
  typeIn(page, ta, "look?");
  page.go("needs/topic/10"); await settle();
  page.go("needs/new/thread"); await settle();
  assert.equal(page.run(`draft.get("new")`), "#identities Can @design look?", "left and back");
  assert.deepEqual(JSON.parse(page.run(`JSON.stringify(newThreadTo(boxOf("new")))`)), { work: "identities", to: null, tags: ["design"], cc: [] });
  page = await liveAt("#needs/new/thread", posts, undefined, { store });   // a reload: a new page over the same storage
  assert.match(page.el("#thread").innerHTML, /<textarea[^>]*>#identities Can @design look\?<\/textarea>/);
  typeIn(page, boxNow(page, "new"), " Thanks");
  assert.deepEqual(await sentBy(page, posts, "new"), [{ text: "#identities Can @design look? Thanks", work: "identities", to: null, tags: ["design"], cc: [], continues: null }]);
  // In a thread too: the reply's draft keeps its pick.
  page.go("needs/topic/10"); await settle();
  typeIn(page, boxNow(page, 10), "@");
  await page.click({ dataset: { tag: "flywheel" } });
  page = await liveAt("#needs/topic/10", posts, undefined, { store });
  typeIn(page, boxNow(page, 10), "go");
  assert.deepEqual((await sentBy(page, posts, 10)).map(b => [b.text, b.tags]), [["@flywheel go", ["flywheel"]]]);
  // Pasted, the same names are text.
  page = await liveAt("#needs/new/thread", posts, undefined, { store });
  editTo(page, boxNow(page, "new"), "#identities Can @design look?");
  page = await liveAt("#needs/new/thread", posts, undefined, { store });
  assert.equal(page.run(`draft.get("new")`), "#identities Can @design look?");
  boxNow(page, "new");
  assert.deepEqual(await sentBy(page, posts, "new"), [{ text: "#identities Can @design look?", work: null, to: null, tags: [], cc: [], continues: null }]);
});

test("General sends no work; a piece of work whose slug is general sends its work; a tag and a copy send to and cc", async () => {
  const posts = [];
  const page = await liveAt("#needs/new/thread", posts);
  page.run(`data.nav.works.push({ slug: "general", name: "General ledger", kind: "work" })`);
  const pickChan = async chan => { typeIn(page, boxNow(page, "new"), "#"); await page.click({ dataset: { chan } }); typeIn(page, page.el("#reply-text"), "x"); };
  await pickChan("");
  assert.equal(page.el("#reply-text").value, "#general x");
  assert.deepEqual((await sentBy(page, posts, "new")).map(b => b.work), [null], "the General row");
  page.go("needs"); await settle(); page.go("needs/new/thread"); await settle();
  await pickChan("general");
  assert.equal(page.el("#reply-text").value, "#general x", "the same text");
  assert.deepEqual((await sentBy(page, posts, "new")).map(b => b.work), ["general"], "the pick, not the text, gives the piece of work");
  page.go("needs"); await settle(); page.go("needs/new/thread"); await settle();
  typeIn(page, boxNow(page, "new"), "@");
  await page.click({ dataset: { tag: "design" } });
  typeIn(page, page.el("#reply-text"), "@");
  await page.click({ dataset: { cc: "flywheel" } });
  assert.deepEqual((await sentBy(page, posts, "new")).map(b => [b.to, b.tags, b.cc]), [["design", [], ["flywheel"]]]);
  page.go("needs"); await settle(); page.go("needs/new/thread"); await settle();
  typeIn(page, boxNow(page, "new"), "@");
  await page.click({ dataset: { tag: "design" } });
  typeIn(page, page.el("#reply-text"), "@");
  await page.click({ dataset: { cc: "design" } });
  assert.equal(page.el("#reply-text").value, "cc @design ");
  assert.deepEqual((await sentBy(page, posts, "new")).map(b => [b.to, b.tags, b.cc]), [[null, [], ["design"]]], "copying a tagged role makes it copied only");
});

test("a new-thread draft of picks only keeps them after leaving the thread and after a reload", async () => {
  const store = new Map(), posts = [];
  let page = await liveAt("#needs/new/thread", posts, undefined, { store });
  const ta = typeIn(page, boxNow(page, "new"), "#");
  await page.click({ dataset: { chan: "identities" } });
  typeIn(page, ta, "@");
  await page.click({ dataset: { tag: "design" } });
  assert.equal(ta.value, "#identities @design ");
  page.go("needs/topic/10"); await settle();
  page.go("needs/new/thread"); await settle();
  assert.equal(page.run(`draft.get("new")`), "#identities @design ", "left and back");
  page = await liveAt("#needs/new/thread", posts, undefined, { store });   // a reload
  assert.match(page.el("#thread").innerHTML, /<textarea[^>]*>#identities @design <\/textarea>/);
  typeIn(page, boxNow(page, "new"), "Look?");
  assert.deepEqual(await sentBy(page, posts, "new"), [{ text: "#identities @design Look?", work: "identities", to: null, tags: ["design"], cc: [], continues: null }]);
  // Started in a channel, the same picks are kept there too.
  page = await liveAt("#w/eval/new/thread", posts, undefined, { store });
  const tb = boxNow(page, "new");
  editTo(page, tb, "");
  typeIn(page, tb, "@");
  await page.click({ dataset: { tag: "design" } });
  page = await liveAt("#w/eval/new/thread", posts, undefined, { store });
  assert.equal(page.run(`draft.get("new")`), "@design ", "the owner's picks, not the channel's start");
});

test("Ask <role> drops a channel pick and its #slug from a draft with words, so the thread is to that role", async () => {
  const posts = [];
  const page = await liveAt("#needs/new/thread", posts);
  const ta = typeIn(page, boxNow(page, "new"), "#");
  await page.click({ dataset: { chan: "eval" } });
  typeIn(page, ta, "half a thought");
  assert.equal(ta.value, "#eval half a thought");
  page.go("needs"); await settle();
  await page.click({ dataset: { ask: "design", asked: "A card" } });
  page.go(page.ctx.location.hash); await settle();
  assert.equal(page.run(`draft.get("new")`), "> A card\n\n@design half a thought");
  boxNow(page, "new");
  assert.deepEqual(await sentBy(page, posts, "new"), [{ text: "> A card\n\n@design half a thought", work: null, to: "design", tags: [], cc: [], continues: null }]);
});

test("#general and a space picks the marked row when its slug is general: a piece of work, or General marked by ↓", async () => {
  const posts = [];
  const page = await liveAt("#needs/new/thread", posts);
  page.run(`data.nav.works.push({ slug: "general", name: "General ledger", kind: "work" })`);
  let ta = typeIn(page, boxNow(page, "new"), "#general");
  assert.deepEqual(rowsOf(page), ["general", ""], "the piece of work, then General");
  typeIn(page, ta, " x");
  assert.equal(ta.value, "#general x");
  assert.deepEqual((await sentBy(page, posts, "new")).map(b => b.work), ["general"], "the marked piece of work");
  page.go("needs"); await settle(); page.go("needs/new/thread"); await settle();
  ta = typeIn(page, boxNow(page, "new"), "#general");
  page.document.activeElement = ta;
  assert.ok(page.key("ArrowDown").prevented);
  assert.match(panelOf(page), /class="tagit marked" data-chan=""/);
  typeIn(page, ta, " x");
  assert.deepEqual((await sentBy(page, posts, "new")).map(b => b.work), [null], "the marked General row");
});

test("each row of Where a new thread goes sends its work, to, tags and cc", async () => {
  const rows = [
    ["a piece of work, a tag and a copy", [["chan", "eval"], ["tag", "design"], ["cc", "flywheel"]], { work: "eval", to: null, tags: ["design"], cc: ["flywheel"] }],
    ["no channel and no tag, a copy only", [["cc", "flywheel"]], { work: null, to: null, tags: [], cc: ["flywheel"] }],
    ["General, a copy of the triage role only", [["chan", ""], ["cc", "surveyor"]], { work: null, to: null, tags: [], cc: ["surveyor"] }],
    ["no channel, one tag, nothing copied", [["tag", "design"]], { work: null, to: "design", tags: [], cc: [] }],
    ["General, one tag, nothing copied", [["chan", ""], ["tag", "design"]], { work: null, to: null, tags: ["design"], cc: [] }],
    ["General, one tag and copies", [["chan", ""], ["tag", "design"], ["cc", "flywheel"], ["cc", "switchyard"]], { work: null, to: null, tags: ["design"], cc: ["flywheel", "switchyard"] }],
    ["no channel, one tag and copies", [["tag", "design"], ["cc", "flywheel"], ["cc", "switchyard"]], { work: null, to: "design", tags: [], cc: ["flywheel", "switchyard"] }],
    ["General, several tags", [["chan", ""], ["tag", "design"], ["tag", "flywheel"]], { work: null, to: ["design", "flywheel"], tags: [], cc: [] }],
    ["no channel, several tags", [["tag", "design"], ["tag", "flywheel"]], { work: null, to: ["design", "flywheel"], tags: [], cc: [] }],
  ];
  for (const [what, picks, want] of rows) {
    const posts = [];
    const page = await liveAt("#needs/new/thread", posts);
    for (const [k, v] of picks) {
      typeIn(page, boxNow(page, "new"), k === "chan" ? "#" : "@");
      await page.click({ dataset: { [k]: v } });
      typeIn(page, boxNow(page, "new"), "x ");
    }
    const [b] = await sentBy(page, posts, "new");
    assert.deepEqual({ work: b.work, to: b.to, tags: b.tags, cc: b.cc }, want, what);
  }
});

test("the box's picks follow edits: an edit before a name moves it, one over it drops it", async () => {
  const page = boot({ fixtures: true, fetch: down });
  const run = (text, picks, to, caret) => JSON.parse(page.run(`JSON.stringify((() => { const e = editOf(${JSON.stringify(text)}, ${JSON.stringify(to)}, ${caret ?? "null"}); return shiftPicks(${JSON.stringify(picks)}, e); })())`));
  const p = [{ kind: "tag", name: "design", at: 3 }];
  assert.deepEqual(run("hi @design x", p, "oh hi @design x"), [{ kind: "tag", name: "design", at: 6 }]);
  assert.deepEqual(run("hi @design x", p, "hi @design xy"), p);
  assert.deepEqual(run("hi @design x", p, "hi @desgn x"), []);
  assert.deepEqual(run("hi @design x", p, "hi  x"), []);
  assert.deepEqual(run("aa @design", [{ kind: "tag", name: "design", at: 3 }], "aaa @design", 1), [{ kind: "tag", name: "design", at: 4 }], "the caret places a letter typed beside the same letter");
  const at0 = [{ kind: "tag", name: "design", at: 0 }];
  for (const ch of ["@", "#", "x"])
    assert.deepEqual(run("@design thanks", at0, ch + "@design thanks", 1), [{ kind: "tag", name: "design", at: 1 }], `${ch} typed just before a pick at 0 moves it`);
  assert.deepEqual(run("#eval hi", [{ kind: "work", name: "eval", at: 0 }], "##eval hi", 1), [{ kind: "work", name: "eval", at: 1 }], "and a channel's pick too");
  assert.equal(page.run(`whole("@designer", { kind: "tag", name: "design", at: 0 })`), false);
  assert.equal(page.run(`whole("@design, hi", { kind: "tag", name: "design", at: 0 })`), true);
});

test("wording: no \"is next\" in a thread, and no line saying replies take minutes", async () => {
  const page = await at("#needs/topic/1", { now: Date.UTC(2026, 11, 6, 12, 0) });
  assert.doesNotMatch(page.el("#thread").innerHTML, /is next|are next|You're next|You&#39;re next|Replies take a few minutes/);
  assert.doesNotMatch(src, /Replies take a few minutes/);
});

test("under 900px a role's post and the owner's post read at one size, and code keeps its size", () => {
  const [wideCss, phone] = phoneCss();
  assert.match(wideCss, /\.post \.text \{[^}]*font-size: 16px;/, "one class draws every post's text");
  assert.match(phone, /\.post \.text, \.post \.head, \.post \.body \{ font-size: 17px; \}/);
  assert.match(phone, /\.post \.body \.md code \{ font-size: 13\.2px; \}/, ".88 of the 15px body it had");
  assert.match(wideCss, /\.head \{ margin: 1px 0 0; font-size: 18px;/, "from 900px a headline keeps its size");
});

test("a time from an earlier day shows the weekday, then the date, then the year: calendar days, not hours", async () => {
  const page = boot({ fixtures: true, fetch: down });
  const now = new Date(2026, 11, 6, 9, 0).getTime();   // Sunday 6 Dec 2026
  const when = (y, m, d, h, min, at = now) => page.run(`when(${new Date(y, m, d, h, min).getTime()}, ${at})`);
  assert.equal(when(2026, 11, 6, 4, 10), "04:10");
  assert.equal(when(2026, 11, 5, 23, 50, new Date(2026, 11, 6, 0, 30).getTime()), "Sat 23:50", "40 minutes ago, yesterday");
  assert.equal(when(2026, 11, 4, 4, 10), "Fri 04:10");
  assert.equal(when(2026, 10, 30, 4, 10), "Mon 04:10", "six days back");
  assert.equal(when(2026, 10, 29, 4, 10), "29 Nov 04:10", "this weekday last week is a date");
  assert.equal(when(2026, 10, 28, 4, 10), "28 Nov 04:10");
  assert.equal(when(2026, 0, 3, 4, 10), "3 Jan 04:10", "no leading zero");
  assert.equal(when(2025, 10, 28, 4, 10), "28 Nov 2025");
  assert.equal(when(2025, 11, 31, 23, 0, new Date(2026, 0, 1, 1, 0).getTime()), "Wed 23:00", "yesterday across the new year");
  const p = await at("#needs/topic/10", { now: Date.UTC(2026, 11, 5, 12, 0) });   // a clock fixed after every fixture time, so the day shown does not depend on today's date
  assert.match(p.el("#thread").innerHTML, /<b>Design<\/b> <time>([A-Z][a-z]{2} |\d{1,2} [A-Z][a-z]{2} )\d\d:\d\d<\/time>/, "a post from an earlier day shows its day");
  assert.match(p.el("#list").innerHTML, /<time>([A-Z][a-z]{2} |\d{1,2} [A-Z][a-z]{2} )\d\d:\d\d<\/time>/, "and so does a row");
});

test("the owner's post shows a grey tick, a filled blue one when picked up by all, and a label naming each role and time", async () => {
  const page = await at("#w/fiber-cutover/topic/30");
  const html = page.el("#thread").innerHTML, tickOf = id => html.match(new RegExp(`id="post-${id}"[^]*?<div class="who">[^]*?</div>`))[0];
  const hm = ms => page.run(`hm(${ms})`);   // the page's own clock format, so the test holds under any locale
  assert.ok(tickOf(30).includes(`class="tick read" role="img" aria-label="Picked up by surveyor, ${hm(1796205610000)}"`));
  assert.ok(tickOf(38).includes(`class="tick" role="img" aria-label="Sent. Picked up by flywheel, ${hm(1796208730000)}"`));
  assert.doesNotMatch(html, /id="post-32"[^]*?class="tick[^]*?id="post-33"/, "a role's post has no tick");
  const both = page.run(`tickHtml({ picked_up: [{ role: "design", at: 1796210470000 }, { role: "switchyard", at: 1796210500000 }], picked_up_by_all: true })`);
  assert.ok(both.includes(`title="Picked up by design, ${hm(1796210470000)}\nPicked up by switchyard, ${hm(1796210500000)}"`), "one line per role");
  assert.match(page.run(`tickHtml({ picked_up: [], picked_up_by_all: false })`), /class="tick" role="img" aria-label="Sent"/);
});

test("the owner's closing post carries a grey tick; a role's closing post carries none", async () => {
  const page = await at("#w/identities/topic/80");
  const closed = page.el("#thread").innerHTML.match(/<p class="event" id="post-82">[^]*?<\/p>/)[0];
  assert.match(closed, /You marked this thread done at [^.]*\.<span class="tick" role="img" aria-label="Sent"/);
  assert.doesNotMatch(page.run(`postHtml({ id: 9, at: 1, sender: "flywheel", kind: "closed", text: "", tags: [], cc: [], picked_up: [], picked_up_by_all: false }, threadCtx({ id: 1, posts: [] }))`), /tick/);
});

test("the activity line: the indicator, then the names in the list's order, at the foot of the thread and on its row", async () => {
  const page = await at("#w/fiber-cutover/topic/30");
  const foot = page.el("#thread").innerHTML.split('id="activity"')[1];
  // One working and one holding: it moves, and its name says each state.
  assert.match(foot, /^><span class="activity moving"><span class="ind" aria-hidden="true"><\/span><span aria-hidden="true">flywheel, surveyor<\/span><span class="sr">Flywheel is working and Surveyor has it<\/span>/);
  const shown = foot.replace(/<span class="sr">[^<]*<\/span>/g, "").split("</p>")[0];
  assert.doesNotMatch(shown, /working|has it|min/, "the names alone are drawn, no words for the state");
  const row = entryOf(page.el("#list").innerHTML, 30);
  assert.match(row, /<span class="eact"><span class="activity moving">[^]*Flywheel is working and Surveyor has it<\/span><\/span><\/span>/, "on its entry, after the reply line");
  // One holding: drawn still, with the indicator and the name.
  page.go("w/identities/topic/85"); await settle();
  assert.match(page.el("#thread").innerHTML, /<span class="activity"><span class="ind"[^>]*><\/span><span aria-hidden="true">design<\/span><span class="sr">Design has it<\/span>/);
  assert.match(page.run(`activityHtml([{ role: "design", state: "has_it", since: 1 }, { role: "surveyor", state: "has_it", since: 2 }])`), /^<span class="activity"><span class="ind"[^>]*><\/span><span aria-hidden="true">design, surveyor<\/span><span class="sr">Design and Surveyor have it<\/span>/, "two holding: still");
  // Two working.
  assert.match(page.run(`activityHtml([{ role: "design", state: "working", since: 1 }, { role: "flywheel", state: "working", since: 2 }])`), /^<span class="activity moving"><span class="ind"[^>]*><\/span><span aria-hidden="true">design, flywheel<\/span><span class="sr">Design and Flywheel are working<\/span>/);
  page.go("needs/topic/10"); await settle();
  assert.doesNotMatch(page.el("#thread").innerHTML, /class="activity/, "nothing drawn for an empty list");
  assert.equal(page.run("activityHtml(null)"), "");
  assert.match(page.run(`activityHtml({ role: "flywheel", state: "working", since: 1 })`), /class="activity moving"[^]*Flywheel is working/, "one object is a list of one");
});

test("the activity line goes when the role posts, and Direct draws it too", async () => {
  const page = await liveAt("#w/fiber-cutover/topic/30", []);
  assert.match(page.el("#thread").innerHTML, /id="activity"/);
  page.run(`data["topics/30"] = { ...data["topics/30"], activity: [], posts: data["topics/30"].posts.concat([{ id: 39, at: 1796209000000, sender: "flywheel", kind: "reply", text: "Moved.", headline: "Moved.", tags: [], cc: [], reply_to: 38, question: null, answered: null, to: null, picked_up: [], picked_up_by_all: false }]) }; renderOpen(false)`);
  assert.match(page.el("#posts").innerHTML, /Moved\./);
  assert.doesNotMatch(page.el("#posts").innerHTML, /id="activity"/);
  const dm = await liveAt("#dm/coordinator", []);
  assert.match(dm.el("#chat-posts").innerHTML, /class="activity moving"[^]*Coordinator is working/);
});

/* ---------- one layout for every post (console-api.md, Amendment 2026-12-05 (7), ticket 33) ---------- */
const MIN = 60 * 1000;
const mkPost = (id, sender, at, extra = {}) => ({ id, at, sender, kind: sender === "owner" ? "reply" : "reply", text: `Post ${id} *text*`, headline: null, tags: [], cc: [], reply_to: null,
  question: null, answered: null, to: null, ...(sender === "owner" ? { picked_up: [], picked_up_by_all: false } : {}), ...extra });
const thread = (posts, extra = {}) => ({ id: posts[0].id, state: "open", owes: [], reading: [], members: ["owner", "design", "flywheel"], posts, activity: [], title: "A thread", continues: null, continued_in: [], ...extra });

test("the owner's post and a role's post are drawn by one code path: mark, name, time, then the text at full width", async () => {
  const page = await liveAt("#needs", []);
  const t = thread([mkPost(1, "design", 1000), mkPost(2, "owner", 1000 + 20 * MIN)]);
  const html = page.run(`postsHtml(threadCtx(${JSON.stringify(t)}))`);
  const post = id => postOf(html, id);
  for (const [id, sender, name] of [[1, "design", "Design"], [2, "owner", "You"]]) {
    const p = post(id);
    assert.match(p, new RegExp(`^id="post-${id}" data-sender="${sender}" data-pid="${id}" tabindex="0"[^>]*><span class="mark[^"]*" data-role="${sender}"`), `${sender}: an article that takes focus, with the writer's mark`);
    assert.match(p, new RegExp(`<div class="who"><b>${name}</b> <time>[^<]+</time>`), `${sender}: the name, then the time`);
    assert.match(p, new RegExp(`<div class="text md"><p>Post ${id} <em>text</em></p>`), `${sender}: the whole text, as Markdown`);
  }
  assert.ok(html.split('<article class="post"').length === 3, "both are the same element");
  assert.doesNotMatch(html, /bubble|class="mine"/, "no bubble for the owner");
  assert.doesNotMatch(src, /class="mine"|class="bubble"/);
});

test("posts by one writer within five minutes show the mark and name once", async () => {
  const page = await liveAt("#needs", []);
  const t0 = new Date(2026, 11, 7, 10, 0).getTime();
  const t = thread([
    mkPost(1, "design", t0), mkPost(2, "design", t0 + 2 * MIN), mkPost(3, "design", t0 + 7 * MIN + 1),   // 3 is over five minutes after 2
    mkPost(4, "owner", t0 + 8 * MIN), mkPost(5, "owner", t0 + 9 * MIN),
    { ...mkPost(6, "yardd", t0 + 9 * MIN), kind: "event", text: "Design copied in flywheel." }, mkPost(7, "owner", t0 + 10 * MIN),   // an event ends the run
    mkPost(8, "flywheel", t0 + 11 * MIN), mkPost(9, "owner", t0 + 12 * MIN)
  ]);
  const html = page.run(`postsHtml(threadCtx(${JSON.stringify(t)}))`);
  const cont = [...html.matchAll(/<article class="post( cont)?" id="post-(\d+)"/g)].filter(m => m[1]).map(m => Number(m[2]));
  assert.deepEqual(cont, [2, 5]);
  const two = postOf(html, 2);
  assert.match(two, /<span class="gap" aria-hidden="true"><\/span>/, "no mark");
  assert.doesNotMatch(two, /<b>Design<\/b>|class="mark/, "no name");
  assert.match(two, /<div class="who"><span class="sr">Design<\/span> <time>/, "a screen reader still hears who wrote it");
  assert.match(postOf(html, 5), /<time>[^<]+<\/time><span class="tick"/, "a grouped post of the owner's keeps its time and tick");
  // Five minutes decides, not the calendar: a run crosses a day line.
  const late = new Date(2026, 11, 6, 23, 58).getTime();
  const across = page.run(`postsHtml(threadCtx(${JSON.stringify(thread([mkPost(1, "design", late), mkPost(2, "design", late + 4 * MIN)]))}))`);
  assert.match(across, /class="post cont" id="post-2"/);
});

test("a role's long post to the owner is cut at a line end past 2,000 bytes with Show more; short ones are whole", async () => {
  const page = await liveAt("#needs", []);
  const t0 = new Date(2026, 11, 7, 10, 0).getTime();
  const lines = Array.from({ length: 60 }, (_, i) => `line ${i} ` + "x".repeat(40)).join("\n");
  const t = thread([{ ...mkPost(1, "design", t0), text: lines }, { ...mkPost(2, "design", t0 + 9 * MIN), text: "short" }]);
  const html = page.run(`postsHtml(threadCtx(${JSON.stringify(t)}))`);
  const m = postOf(html, 1).match(/<div class="text md">([^]*?)<\/div><div class="fold" data-whole><button [^>]*data-fold-to="open" aria-expanded="false"[^>]*>Show more<\/button>/);
  assert.ok(m, "cut with Show more");
  const shown = m[1].replace(/<[^>]+>/g, "").replace(/\n/g, " ");
  assert.ok(Buffer.byteLength(shown) <= 2000 + 60);
  assert.match(shown, /line \d+ x{40} ?$/, "ends at a whole line");
  assert.doesNotMatch(postOf(html, 2), /class="fold"/);
});

test("every unanswered question to the owner in an open thread owed to them is edged in yellow", async () => {
  const page = await at("#needs/topic/10");
  const t = JSON.parse(JSON.stringify(page.run(`data["topics/10"]`)));
  const q = t.posts.find(p => p.id === 18), q2 = { ...JSON.parse(JSON.stringify(q)), id: 99, at: q.at + 1000 };
  t.posts.push(q2);
  const html = page.run(`postsHtml(threadCtx(${JSON.stringify(t)}))`);
  assert.match(postOf(html, 18), /question owed/);
  assert.match(postOf(html, 99), /question owed/);
});

test("the tick sits beside the time on the owner's posts, grey when stored and blue when picked up by all", async () => {
  const page = await at("#w/fiber-cutover/topic/30");
  const html = page.el("#thread").innerHTML, who = id => postOf(html, id).match(/<div class="who">[^]*?<\/div>/)[0];
  assert.match(who(30), /^<div class="who"><b>You<\/b> <time>[^<]+<\/time><span class="tick read" role="img"/, "picked up by every role that owes: filled blue, after the time");
  assert.match(who(38), /^<div class="who"><b>You<\/b> <time>[^<]+<\/time><span class="tick" role="img" aria-label="Sent\. Picked up by flywheel/, "stored: grey, after the time");
  assert.doesNotMatch(who(32), /tick/, "a role's post has none");
  const css = fs.readFileSync(path.join(__dirname, "app.css"), "utf8");
  assert.match(css, /\.tick\.read svg circle \{ fill: var\(--tick\); stroke: var\(--tick\); \}/);
  assert.match(css, /\.tick svg \{[^}]*stroke: var\(--quiet\);/);
});

test("a question's card sits under the asking post, edged in yellow while owed, and shows the answer chosen after", async () => {
  const owed = await at("#needs/topic/10");
  const q = postOf(owed.el("#thread").innerHTML, 18);
  assert.match(q, /^id="post-18" data-sender="design"[^>]*><span class="mark[^]*?<div class="who"><b>Design<\/b> <time>[^<]+<\/time><\/div><\/div><section class="question owed"/, "the post's mark, name and time, then the card, outside the text's cell so it can span the column");
  assert.match(q, /<div class="qlabel">Asks you<\/div><p class="head">Keep the touch off, given the browser gap\?<\/p>/);
  assert.match(q, /<div class="rec md">[^]*<div class="picks" role="group" aria-label="Your answer">[^]*data-pick="A"[^]*<\/section>/, "the recommendation, then the answers as buttons");
  const page30 = await at("#w/fiber-cutover/topic/30");
  await page30.click({ dataset: { unfold: "34" } });
  const answered = postOf(page30.el("#posts").innerHTML, 34);
  assert.match(answered, /<section class="question done"/, "answered: no yellow edge");
  assert.doesNotMatch(answered, /question owed|data-pick/);
  assert.match(answered, /<div class="qlabel">Switchyard answered [^<]+<button [^>]*>Hide<\/button><\/div>/);
  assert.match(answered, /<p class="answered"><b>Switchyard's answer:<\/b> A, Move now with 2 workers<\/p>/);
  // A question to the owner in a closed thread is owed by nobody: no edge.
  owed.run(`data["topics/10"].state = "closed"`);
  assert.doesNotMatch(owed.run(`postHtml(data["topics/10"].posts.find(p => p.id === 18), threadCtx(data["topics/10"]))`), /question owed/);
  const css = fs.readFileSync(path.join(__dirname, "app.css"), "utf8");
  const rule = sel => css.match(new RegExp(`\\n${sel.replace(/\./g, "\\.")} \\{[^}]*\\}`))[0];
  assert.match(rule(".question.owed"), /var\(--lamp\)/, "yellow while owed");
  assert.doesNotMatch(rule(".question"), /lamp/, "and only then");
});

test("day lines, the header line and the activity line are placed as ruled; an event line is centred", async () => {
  const now = new Date(2026, 11, 7, 12, 0).getTime();   // Monday 7 Dec 2026
  const page = boot({ fixtures: true, fetch: fromFixtures, hash: "#needs", wide: true, now });
  await settle();
  const d = (day, h) => new Date(2026, 11, day, h, 0).getTime();
  const t = thread([mkPost(1, "owner", d(3, 9)), mkPost(2, "design", d(6, 9)), mkPost(3, "design", d(6, 23)), { ...mkPost(4, "yardd", d(7, 8)), kind: "event", text: "Design copied in flywheel." }, mkPost(5, "owner", d(7, 9))],
    { activity: [{ role: "design", state: "working", since: d(7, 9) }] });
  const html = page.run(`threadPosts(${JSON.stringify(t)})`);
  const seq = [...html.matchAll(/<p class="day" role="separator">([^<]+)<\/p>|id="post-(\d+)"|id="activity"/g)].map(m => m[1] || (m[2] ? `#${m[2]}` : "activity"));
  assert.deepEqual(seq, ["Thu 3 Dec", "#1", "Yesterday", "#2", "#3", "Today", "#4", "#5", "activity"], "a line for each day, the activity line after the last post");
  assert.equal(page.run(`dayLabel(${new Date(2025, 10, 28, 9).getTime()})`), "Fri 28 Nov 2025", "an earlier year shows its year");
  // The bar: Back, the place, the title, the members, then ⋯, on one row (Amendment 2026-12-07 (19)).
  const shown = (await at("#w/fiber-cutover/topic/30", { now })).el("#thread").innerHTML, head = shown.match(/<header class="one">[^]*?<\/header>/)[0];
  const at_ = s => head.indexOf(s);
  assert.ok(at_('class="back"') < at_('class="place"') && at_('class="place"') < at_('id="thread-title"') && at_('id="thread-title"') < at_('class="people"') && at_('class="people"') < at_("data-more="), head);
  assert.match(head, /<a class="place" href="#w\/fiber-cutover" data-place>Fiber cutover<\/a>/);
  const css = fs.readFileSync(path.join(__dirname, "app.css"), "utf8");
  assert.match(css, /\n\.event \{[^}]*text-align: center;/);
  assert.match(css, /\n\.day \{[^}]*text-align: center;/);
});

test("section headings in the left column, the lists and the channel follow Amendment 2026-12-07 (20)'s Spacing", () => {
  const css = fs.readFileSync(path.join(__dirname, "app.css"), "utf8");
  const rule = sel => (css.match(new RegExp(`\\n${sel.replace(/[.()]/g, "\\$&")} \\{[^}]*\\}`)) || [""])[0];
  for (const sel of [".work h2", ".threads header.sub h2", "h3.sec"]) {
    assert.match(rule(sel), /font-size: 13px;/, sel);
    assert.match(rule(sel), /font-weight: 600;/, sel);
    assert.match(rule(sel), /color: var\(--quiet\);/, sel);
  }
  assert.match(rule("h3.sec"), /margin: 14px 0 6px;/);
  assert.match(rule(".threads header.sub"), /padding-top: 14px; padding-bottom: 6px;/);
  assert.match(rule(".work h2"), /margin: 12px 10px 4px;/, "with the column's 2px gap, 14px above and 6px below");
  assert.doesNotMatch(css, /padding-top: 26px/, "no heading keeps 26px above it");
  assert.match(rule(".t .root"), /font-size: 15px;/, "the root text is 15px and cut at two lines");
  assert.match(rule(".t > .mark"), /width: 34px; height: 34px;/, "a channel entry's mark is 34px");
  assert.match(css, /\n  \.thread:has\(> header\.one\) \.posts > \.event:has\(\+ \.day\) \{ margin-bottom: 0; \}/, "an event line before a day line keeps no 20px under it");
  assert.match(css, /\n\.posts > \.day \+ \.post\.cont \{ margin-top: 0; \}/, "a continued post right after a day line sits 4px below it");
});

test("the dark text overrides come after the light rules they override", () => {
  const css = fs.readFileSync(path.join(__dirname, "app.css"), "utf8");
  const dark = css.lastIndexOf("@media (prefers-color-scheme: dark)"), dk = css.indexOf(".body { color: var(--ink); }", dark);
  assert.ok(dk > dark && dark > css.lastIndexOf("\n.body {"));
});

/* ---------- Console 51: the thread: a one-row header, Reply in a post's menu, every post in full ---------- */
/* A page with a clipboard; `copied` holds what was copied. */
/* A clock the test moves by hand: the page's timers fire only when advance() passes their time. */
function fakeClock() {
  let now = 0, next = 1;
  const due = new Map();
  return {
    setTimeout: (f, ms = 0) => { const id = next++; due.set(id, { at: now + ms, f }); return id; },
    clearTimeout: id => { due.delete(id); },
    advance(ms) {
      now += ms;
      for (const [id, t] of [...due].sort((a, b) => a[1].at - b[1].at)) if (t.at <= now && due.has(id)) { due.delete(id); t.f(); }
    }
  };
}
async function menuAt(hash, posts, wide, clock, now = null) {
  const copied = [];
  const page = boot({ fixtures: false, fetch: live(posts), hash, wide, touch: !wide, now,
    globals: { ...(clock ? { setTimeout: clock.setTimeout, clearTimeout: clock.clearTimeout } : {}), navigator: { credentials: { get: async () => ({ toJSON: () => ({ id: "cred" }) }) }, clipboard: { writeText: async t => { copied.push(t); } } } } });
  await settle();
  return { page, copied };
}
const sheetActions = page => [...page.el("#sheet-body").innerHTML.matchAll(/<button [^>]*>([\s\S]*?)<\/button>/g)].map(m => m[1].replace(/<[^>]+>/g, ""));
/* The rows of a post's menu from 900px, each its label and its key; null while it is closed. */
const menuRows = page => !page.run("state.menu") || page.el("#pmenu").hidden ? null : [...page.el("#pmenu").innerHTML.matchAll(/<button [^>]*role="menuitem"[^>]*>[\s\S]*?<span class="ml">([^<]*)<\/span>(?:<kbd>([^<]*)<\/kbd>)?<\/button>/g)].map(m => m[2] ? `${m[1]} ${m[2]}` : m[1]);
const focusPost = (page, id) => { page.document.activeElement = { dataset: { pid: String(id), sender: "design" }, classList: { contains: c => c === "post" } }; };

test("the bar is one row: the place, the title on one line, the members and ⋯; the title shows the whole title under the bar until pressed again, Escape or a scroll", async () => {
  const title = "A title of exactly one hundred and twenty bytes, written to be longer than one line of the header at any width of it, ok";
  assert.equal(Buffer.byteLength(title), 120);
  for (const wide of [false, true]) {
    const { page } = await menuAt("#needs/topic/10", [], wide, null, Date.UTC(2026, 11, 6, 12, 0));
    page.run(`data["topics/10"].title = ${JSON.stringify(title)}; renderOpen(true)`);
    const html = page.el("#thread").innerHTML, head = html.match(/<header class="one">[\s\S]*?<\/header>/)[0];
    const at_ = s => head.indexOf(s);
    const order = ['class="back"', 'class="place" href="#w/identities"', 'id="thread-title"', 'class="people"', 'class="ico dots"', 'id="thread-full"'].map(at_);
    assert.ok(order.every((x, k) => x >= 0 && (k === 0 || x > order[k - 1])), "Back (under 900px), the place, the title, the members, ⋯: " + head);
    assert.match(head, /<a class="place" href="#w\/identities" data-place>Identities<\/a><span class="sep" aria-hidden="true"> \/ <\/span>/);
    assert.match(head, new RegExp(`<button type="button" class="ttl" id="thread-title" data-fulltitle aria-expanded="false" aria-controls="thread-full" title="${title}">${title}</button>`), "the title is the bar's tooltip");
    assert.match(head, /<span class="n" aria-hidden="true">6<\/span>/, "six members");
    assert.match(head, new RegExp(`<p class="fullpanel" id="thread-full" hidden>${title}</p>`), "the whole title is hidden until the title is pressed");
    assert.doesNotMatch(html, /fulltitle"|class="intro"/, "the first block holds no title, and this thread has no ticket or continuation lines");
    assert.match(html, /<div class="posts" id="posts"><p class="day"/, "the posts start at once");
    const bar = () => page.el("#thread > header.one").outerHTML || "";
    const shown = () => page.run("state.full") === "10" && /id="thread-full">/.test(bar()) && /aria-expanded="true"/.test(bar());
    const gone = () => page.run("state.full") === null && /id="thread-full" hidden>/.test(bar());
    await page.click({ dataset: { fulltitle: "" } });
    assert.ok(shown(), "pressing the title shows the whole title under the bar");
    await page.click({ dataset: { fulltitle: "" } });
    assert.ok(gone(), "pressing it again closes it");
    await page.click({ dataset: { fulltitle: "" } });
    page.key("Escape");
    assert.ok(gone(), "Escape closes it");
    assert.equal(page.run("state.open && state.open.id"), "10", "and only it: the thread stays open");
    await page.click({ dataset: { fulltitle: "" } });
    page.fire("scroll", {});
    assert.ok(gone(), "scrolling closes it");
  }
  const css = fs.readFileSync(path.join(__dirname, "app.css"), "utf8");
  assert.match(css, /\.thread > header\.one \{ flex-wrap: nowrap;[^}]*border-bottom: 0;/, "the bar does not wrap and has no rule under it");
  assert.match(css, /\.thread > header\.one\.scrolled \{ box-shadow: [^}]+\}/, "its shadow comes with .scrolled");
  assert.match(css, /\n\.ttl \{[^}]*white-space: nowrap; overflow: hidden; text-overflow: ellipsis;/, "the title is one line, cut with an ellipsis");
  assert.match(css, /\n\.fullpanel \{[^}]*white-space: normal; overflow-wrap: anywhere;/, "the whole title wraps");
});

test("the bar's place: the piece of work; a Direct thread's role, linking to their Direct conversation; else General (D-382-1)", async () => {
  const page = await at("#needs");
  const place = t => page.run(`placeLink(${t})`);
  assert.equal(place(`{ work: "fiber-cutover", members: ["owner", "design"] }`), '<a class="place" href="#w/fiber-cutover" data-place>Fiber cutover</a>');
  assert.equal(place(`{ work: null, members: ["owner", "coordinator"] }`), '<a class="place" href="#dm/coordinator" data-place>Coordinator</a>', "the owner and one role");
  assert.equal(place(`{ work: null, members: ["owner", "flywheel", "surveyor"] }`), '<a class="place" href="#general" data-place>General</a>');
  assert.equal(place(`{ work: null, members: ["flywheel", "surveyor"] }`), '<a class="place" href="#general" data-place>General</a>', "two roles with no work");
});

test("the first block holds the ticket and continuation lines when the thread has them, and no title, members or \"is next\"", async () => {
  const page = await at("#needs/topic/10");
  const t = `{ ...data["topics/10"], ticket: "t-118", owes: ["owner"], continues: { id: 5, title: "Passkeys, first pass" }, continued_in: [{ id: 9, title: "Passkeys, round two" }] }`;
  const html = page.run(`threadPosts(${t})`), intro = html.match(/^<div class="intro" id="thread-intro">([\s\S]*?)<\/div>/);
  assert.ok(intro, html.slice(0, 300));
  assert.deepEqual([...intro[1].matchAll(/<p class="where">([\s\S]*?)<\/p>/g)].map(m => m[1].replace(/<[^>]+>/g, "")), ["About t-118.", "Continues Passkeys, first pass.", "Continued in Passkeys, round two."]);
  assert.match(intro[1], /<a href="#inbox\/t\/t-118">t-118<\/a>/);
  assert.doesNotMatch(intro[1], /Touch ID|You|Surveyor|next|Identities/, "no title, members, place or who is next");
  assert.doesNotMatch(page.run(`threadPosts(data["topics/10"])`), /id="thread-intro"/, "a thread with none has no first block");
});

test("under 900px a post has no bar and a long press opens Reply, Copy text and Copy link as compact rows; a reply made so carries reply_to and quotes the post", async () => {
  const [wideCss, phone] = phoneCss();
  assert.match(phone, /\.pbar \{ display: none; \}/, "no bar under 900px");
  assert.match(wideCss, /\.post:hover > \.pbar, \.post:focus-within > \.pbar, \.post\.menu-on > \.pbar \{ visibility: visible; \}/, "from 900px it shows on hover and focus");
  assert.match(wideCss, /\n\.pbar \{[^}]*visibility: hidden;/);
  const posts = [];
  const clock = fakeClock();
  const { page, copied } = await menuAt("#needs/topic/10", posts, false, clock);
  const el = { dataset: { pid: "12" } };
  const press = (target, move) => {
    page.fire("touchstart", { target, touches: [{ clientX: 100, clientY: 100 }] });
    if (move) page.fire("touchmove", { target, touches: [{ clientX: 100, clientY: 100 + move }] });
  };
  const onPost = { closest: sel => sel === "#posts .post" ? el : null };
  // A press that moves is a scroll; one on a link is the link's: neither opens anything.
  press(onPost, 30); clock.advance(600); page.fire("touchend", { target: onPost });
  press({ closest: sel => sel === "#posts .post" ? el : sel.startsWith("a,") ? {} : null }); clock.advance(600); page.fire("touchend", { target: onPost });
  assert.equal(page.el("#sheet").open, false, "a scroll or a press on a link opens no sheet");
  press(onPost);
  clock.advance(499);
  assert.equal(page.el("#sheet").open, false, "not before half a second");
  clock.advance(1);
  assert.equal(page.el("#sheet").open, true, "a press held still for half a second opens the post's menu");
  assert.ok(page.fire("touchend", { target: onPost }).prevented, "the lifted finger does nothing else");
  assert.deepEqual(sheetActions(page), ["Reply", "Copy text", "Copy link", "Cancel"]);
  const body = page.el("#sheet-body").innerHTML;
  assert.match(body, /<h3 id="sheet-title">Design, [^<]+<\/h3>/);
  assert.match(body, /<div class="acts list-acts rows">/, "the rows are compact rows");
  for (const [attr, label] of [["data-replyto", "Reply"], ["data-copy", "Copy text"], ["data-copylink", "Copy link"]])
    assert.match(body, new RegExp(`<button type="button" class="srow" ${attr}="12"><svg[^>]*aria-hidden="true">[\\s\\S]*?</svg><span>${label}</span></button>`), `${label}: a row with its icon`);
  assert.equal(page.run("state.menu"), null, "no menu beside the post under 900px");
  await page.click({ dataset: { copy: "12" } }); await settle();
  assert.deepEqual(copied, [page.run(`data["topics/10"].posts.find(p => p.id === 12).text`)], "Copy text copies the post's text");
  assert.equal(page.el("#sheet").open, false);
  press(onPost); clock.advance(600); page.fire("touchend", { target: onPost });
  await page.click({ dataset: { copylink: "12" } }); await settle();
  assert.equal(copied[1], "https://yard.example/#inbox/topic/10/post/12", "Copy link copies the post's address");
  assert.equal(page.el("#sheet").open, false);
  press(onPost); clock.advance(600); page.fire("touchend", { target: onPost });
  await page.click({ dataset: { replyto: "12" } });
  assert.equal(page.el("#sheet").open, false);
  assert.match(page.el(".ctop").innerHTML, /Replying to Design: The touch only stops an agent/, "the box shows the post quoted");
  box(page, 10, "Why not both?");
  await page.click({ dataset: { send: "10" }, disabled: false });
  assert.deepEqual(posts, [["api/topics/10/reply", { text: "Why not both?", reply_to: 12, tags: [], cc: [] }, false]]);
});

test("a focused post's menu key and Shift+F10 open its sheet at 390px and its menu under ⋯ at 1280px, with Reply, Copy text and Copy link", async () => {
  for (const wide of [false, true]) {
    const posts = [], at = wide ? "1280px" : "390px";
    const { page } = await menuAt("#needs/topic/10", posts, wide);
    assert.match(page.el("#thread").innerHTML, /<article class="post[^"]*" id="post-14" data-sender="[a-z]+" data-pid="14" tabindex="0" aria-label="[^"]+">/, `${at}: a post takes focus`);
    const bar = page.el("#thread").innerHTML.match(/id="post-14"[\s\S]*?<div class="pbar" role="toolbar" aria-label="Actions on this post">((?:<button [^>]*>[\s\S]*?<\/button>)+)<\/div><\/article>/);
    assert.ok(bar, `${at}: the post carries its bar`);
    assert.deepEqual([...bar[1].matchAll(/aria-label="([^"]+)" title="([^"]+)"/g)].map(m => m[1] === m[2] && m[1]), ["Reply", "Copy text", "Copy link", "More actions"], `${at}: each with its accessible name and tooltip`);
    assert.match(bar[1], /data-pmenu="\d+" aria-haspopup="menu" aria-expanded="false"/);
    for (const [label, key, mods] of [["the menu key", "ContextMenu", {}], ["Shift+F10", "F10", { shiftKey: true }]]) {
      focusPost(page, 14);
      const e = page.key(key, mods);
      if (wide) {
        assert.ok(e.prevented && !page.el("#sheet").open, `${at}: ${label} opens no dialog`);
        assert.deepEqual(menuRows(page), ["Reply R", "Copy text Ctrl+C", "Copy link"], `${at}: ${label} opens the menu`);
        assert.equal(page.run("state.menu.pid"), "14");
        assert.ok(page.fire("contextmenu", { target: Object.assign(inPost(14), { dataset: { pid: "14" } }), clientX: 900, clientY: 700 }).prevented, `${at}: the contextmenu the key also sends is the page's`);
        assert.equal(page.run("state.menu.pid"), "14");
        page.key("Escape");
        assert.equal(menuRows(page), null, `${at}: Escape closes it`);
        assert.equal(page.run("state.open && state.open.id"), "10", `${at}: and only it`);
      } else {
        assert.ok(e.prevented && page.el("#sheet").open, `${at}: ${label} opens the sheet`);
        assert.deepEqual(sheetActions(page), ["Reply", "Copy text", "Copy link", "Cancel"], `${at}: ${label}`);
        page.el("#sheet").close();
      }
    }
    focusPost(page, 14);
    assert.ok(!page.key("F10").prevented && !page.el("#sheet").open && menuRows(page) === null, `${at}: F10 alone does nothing`);
    page.document.activeElement = { tagName: "TEXTAREA", id: "reply-text", dataset: {}, classList: { contains: () => false } };
    assert.ok(!page.key("ContextMenu").prevented && !page.el("#sheet").open && menuRows(page) === null, `${at}: the menu key in the box is the box's`);
    focusPost(page, 14); page.key("ContextMenu");
    await page.click({ dataset: { replyto: "14" } });
    assert.equal(menuRows(page), null, `${at}: Reply closes the menu`);
    assert.match(page.el(".ctop").innerHTML, /Replying to /, `${at}: the reply quotes the post`);
    box(page, 10, "Agreed.");
    await page.click({ dataset: { send: "10" }, disabled: false });
    assert.deepEqual(posts, [["api/topics/10/reply", { text: "Agreed.", reply_to: 14, tags: [], cc: [] }, false]], `${at}: the reply carries reply_to`);
  }
});

test("a role's post in a thread the owner is not in is drawn in full, with Show more past 2,000 bytes; only a card from yardd keeps Show the detail", async () => {
  const { page } = await menuAt("#needs/topic/50", [], true);
  const t = page.run(`data["topics/50"]`);
  assert.ok(!t.members.includes("owner") && t.state === "open");
  const html = page.el("#thread").innerHTML;
  assert.match(postOf(html, 51), /<div class="text md"><p>Seen again on the box, in a merge this time\.[^]*<div class="fold" data-whole><button [^>]*>Show more<\/button>/, "the long post is whole up to its cut, then Show more");
  assert.match(postOf(html, 52), /<div class="text md"><p>The path was too long for Linux\. Fixed in the config\.<\/p>/);
  assert.doesNotMatch(html, /Show the detail|<p class="head">/, "no role's post is headline first or folded");
  // A card from yardd in the same thread keeps its detail fold (Amendment 14); a role's post beside it has none.
  const card = post({ id: 53, sender: "yardd", kind: "alert", card_rule: true, headline: "Socket test (t-9) is stopped: CI failed", text: "Socket test (t-9) is stopped: CI failed\n\nIt waits on a role.", detail: "seen: socket path 126 bytes" });
  const role = post({ id: 54, sender: "flywheel", headline: "First line", text: "First line\nSecond line" });
  const drawn = page.run(`(() => { const t = JSON.parse(JSON.stringify(data["topics/50"])); t.posts.push(${JSON.stringify(card)}, ${JSON.stringify(role)}); return postsHtml(threadCtx(t)); })()`);
  assert.match(postOf(drawn, 53), /<details><summary><span class="more">Show the detail<\/span>[^]*<pre class="detail">seen: socket path 126 bytes<\/pre><\/details>/);
  assert.doesNotMatch(postOf(drawn, 54), /<details|Show the detail/);
  assert.match(postOf(drawn, 54), /<p>First line<br>\nSecond line<\/p>/);
});

test("an open long post has Show less after its last line and no control above the opened text; a poll keeps it open (D-362-1)", async () => {
  const page = await liveAt("#needs", []);
  const t0 = new Date(2026, 11, 7, 10, 0).getTime();
  const lines = Array.from({ length: 60 }, (_, i) => `line ${i} ` + "x".repeat(40)).join("\n");
  const t = thread([{ ...mkPost(1, "design", t0), text: lines }]);
  const draw = () => postOf(page.run(`postsHtml(threadCtx(${JSON.stringify(t)}))`), 1);
  // Closed: "Show more" after the first part, the rest hidden, "Show less" only inside the hidden rest.
  const closed = draw();
  assert.match(closed, /<\/div><div class="fold" data-whole><button type="button" class="foldbtn" data-fold="p1" data-fold-to="open" aria-expanded="false" aria-controls="fold-p1">Show more<\/button><div class="foldrest" id="fold-p1" hidden><div class="text md">[^]*line 59 x{40}<\/p>\n<\/div><button type="button" class="foldbtn" data-fold="p1" data-fold-to="close" aria-expanded="true" aria-controls="fold-p1">Show less<\/button><\/div><\/div>/);
  assert.doesNotMatch(closed, /<details|<summary/, "no <details>: the control that closes cannot sit above the text");
  // Pressed: the state is kept, "Show more" hidden, the rest shown, focus on "Show less".
  const less = { dataset: { fold: "p1", foldTo: "close" }, focus() { this.focused = true; } };
  const more = { dataset: { fold: "p1", foldTo: "open" }, hidden: false, focus() { this.focused = true; }, getBoundingClientRect: () => ({ top: 0, bottom: 44 }) };
  const rest = { hidden: true, querySelector: () => less };
  const fold = { querySelector: q => q.includes("open") ? more : rest };
  more.closest = less.closest = () => fold;
  await page.click(more);
  assert.ok(more.hidden && !rest.hidden && less.focused, "open: Show more is gone and Show less, at the foot, has focus");
  const opened = draw();
  assert.match(opened, /data-fold-to="open" aria-expanded="false" aria-controls="fold-p1" hidden>Show more<\/button><div class="foldrest" id="fold-p1">[^]*line 59[^]*Show less<\/button><\/div><\/div>/, "a redraw keeps it open, Show less last");
  await page.click(less);
  assert.ok(!more.hidden && rest.hidden && more.focused, "closed: Show more is back and has focus");
  assert.match(draw(), /aria-controls="fold-p1">Show more<\/button><div class="foldrest" id="fold-p1" hidden>/, "a redraw keeps it closed");
});

test("Show less scrolls by the least amount that brings Show more fully clear of the header and the composer, and not at all when it is", async () => {
  const page = await liveAt("#needs", []);
  const by = (top, bottom) => page.run(`scrollToShow({ top: ${top}, bottom: ${bottom} }, 60, 700)`);
  assert.equal(by(300, 344), 0, "in view: nothing scrolls");
  assert.equal(by(60, 104), 0, "just under the header: nothing scrolls");
  assert.equal(by(-500, -456), -560, "above the screen: up until it sits under the header");
  assert.equal(by(30, 74), -30, "half under the header: up by the covered part");
  assert.equal(by(680, 724), 24, "half under the composer: down by the covered part");
});

test("a code excerpt's rest ends with Show less, and Enter and Space on a fold's control are left to the button", async () => {
  const page = boot({ fixtures: true, fetch: down });
  await tick();
  const text = Array.from({ length: 9 }, (_, i) => `+line ${i}`).join("\n");
  const p = { id: 8, at: 1, sender: "yardd", kind: "question", to: "owner", text: "T", headline: "T", tags: [], cc: [], reply_to: null, answered: null,
    question: { context: [], recommendation: "R", options: [], diffs: [{ path: "a.yml", text, shown: 2 }, { path: "b.yml", text, shown: 3 }] } };
  const html = page.run(`questionHtml(${JSON.stringify(p)}, { id: null }, { posts: [], ids: new Set() })`);
  assert.match(html, />7 more lines<\/button><div class="foldrest" id="fold-q8_d0" hidden><pre><code>\+line 2[^]*\+line 8<\/code><\/pre><button [^>]*data-fold="q8\.d0" data-fold-to="close" aria-expanded="true"[^>]*>Show less<\/button><\/div>/);
  assert.match(html, />6 more lines<\/button><div class="foldrest" id="fold-q8_d1" hidden>/, "each file's excerpt folds on its own");
  page.document.activeElement = { tagName: "BUTTON", dataset: { fold: "q8.d0", foldTo: "open" }, classList: { contains: () => false } };
  for (const k of ["Enter", " "]) assert.equal(page.key(k).prevented, false, `${JSON.stringify(k)} reaches the button`);
});

test("a long post cut inside a fenced code block is code when folded, and Show more opens the whole body once", async () => {
  const { page } = await menuAt("#needs", [], true);
  const code = Array.from({ length: 80 }, (_, i) => `let line_${i} = ${i}; // a line of code`).join("\n");
  const text = "The log:\n\n```rust\n" + code + "\n```\n\nThat is all.";
  const html = page.run(`longText(${JSON.stringify(text)}, new Set())`);
  const [head, rest] = html.split('<div class="fold" data-whole>');
  assert.ok(rest, "it is cut");
  assert.match(head, /<pre><code class="language-rust">let line_0 = 0;[^]*<\/code><\/pre>/, "the shown part is code, closed");
  const ruled = rest.replace(/^<button[^]*?<\/button><div class="foldrest"[^>]*>/, "").replace(/<button [^>]*>Show less<\/button><\/div><\/div>$/, "");
  assert.equal(ruled, page.run(`mdHtml(${JSON.stringify(text)}, new Set(), "text")`), "Show more opens the whole body, rendered once");
  assert.match(ruled, /^<div class="text md"><p>The log:<\/p>\n<pre><code class="language-rust">let line_0 = 0;[^]*line_79 = 79;[^]*<\/code><\/pre>\n<p>That is all\.<\/p>/, "one code block from the first line to the last, then prose");
  assert.doesNotMatch(html, /<p>let line_/, "no code line is drawn as prose");
  assert.equal((ruled.match(/let line_(\d+) =/g) || []).length, 80, "every line once in the opened body");
  // A fence closed before the cut, and a ~~~ fence, leave the cut as it was.
  assert.equal(page.run(`openFence("~~~\\nx\\n~~~\\nprose")`), null);
  assert.equal(page.run(`openFence("~~~~ sh\\nx\\n~~~")`).line, "~~~~ sh", "a shorter close does not close it");
  assert.equal(page.run(`openFence("\`\`\`a\`b\\nx")`), null, "a backtick fence's info has no backtick");
});

test("the cut past 2,000 bytes never splits a character, and a fence inside a blockquote stays code in the quote on both sides", async () => {
  const { page } = await menuAt("#needs", [], true);
  // No line end before the cut: 1,997 ASCII bytes, then an emoji (4 bytes, two UTF-16 units) across the 2,000th byte.
  const text = "a".repeat(1997) + "😀" + " and more text after it. ".repeat(10);
  const html = page.run(`longText(${JSON.stringify(text)}, new Set())`);
  assert.doesNotMatch(html, /\uFFFD|[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/, "no replacement character and no lone half of a pair");
  const [head, opened] = html.split('<div class="fold" data-whole>');
  assert.doesNotMatch(head, /😀/, "it does not fit in the first 2,000 bytes, so it is after the cut");
  assert.equal((opened.match(/😀/g) || []).length, 1, "the opened body has it, whole");
  // A long fenced block inside a blockquote: both halves are code inside a quote.
  const code = Array.from({ length: 80 }, (_, i) => `> let line_${i} = ${i}; // a line of code`).join("\n");
  const quoted = "Quoted:\n\n> ```rust\n" + code + "\n> ```\n\nAfter.";
  const q = page.run(`longText(${JSON.stringify(quoted)}, new Set())`), [qh, qr] = q.split('<div class="fold" data-whole>');
  assert.ok(qr, "it is cut");
  assert.match(qh, /<blockquote>\n<pre><code class="language-rust">let line_0 = 0;[^]*<\/code><\/pre>\n<\/blockquote>/, "the shown part is code in a quote");
  assert.match(qr, /<div class="text md"><p>Quoted:<\/p>\n<blockquote>\n<pre><code class="language-rust">let line_0 = 0;[^]*line_79 = 79;[^]*<\/code><\/pre>\n<\/blockquote>\n<p>After\.<\/p>/, "opened, it is one code block in one quote");
  assert.doesNotMatch(q, /<p>let line_|<p>&gt; let/, "no code line is drawn as prose");
  assert.equal((qr.match(/let line_(\d+) =/g) || []).length, 80, "every line once in the opened body");
  assert.equal(page.run(`openFence("> \\x60\\x60\\x60\\nx\\n\\x60\\x60\\x60")`).prefix, "> ", "a fence at the top level does not close one in a quote");
});

test("opening a long post hides its folded part, and closing shows it again", async () => {
  const page = await liveAt("#needs", []);
  const headEl = { hidden: false };
  const less = { dataset: { fold: "p1", foldTo: "close" }, focus() {} };
  const more = { dataset: { fold: "p1", foldTo: "open" }, hidden: false, focus() {}, getBoundingClientRect: () => ({ top: 0, bottom: 44 }) };
  const rest = { hidden: true, querySelector: () => less };
  const fold = { dataset: { whole: "" }, previousElementSibling: headEl, querySelector: q => q.includes("open") ? more : rest };
  more.closest = less.closest = () => fold;
  await page.click(more);
  assert.ok(headEl.hidden && more.hidden && !rest.hidden, "opened: the folded part is hidden, the whole body shows");
  await page.click(less);
  assert.ok(!headEl.hidden && !more.hidden && rest.hidden, "closed: the folded part is back");
});
/* D-373-1: "Show more" opens the whole body as one Markdown document, so the text after the cut never leaves its container. */
const folded = (page, text) => {
  const html = page.run(`longText(${JSON.stringify(text)}, new Set())`), [head, rest] = html.split('<div class="fold" data-whole>');
  assert.ok(rest, "it is cut");
  const opened = rest.replace(/^<button[^]*?<\/button><div class="foldrest"[^>]*>/, "").replace(/<button [^>]*>Show less<\/button><\/div><\/div>$/, "");
  assert.equal(opened, page.run(`mdHtml(${JSON.stringify(text)}, new Set(), "text")`), "the opened body is the whole text, rendered once");
  return { head, opened };
};
test("opening a post cut inside a list item shows the rest in the same item", async () => {
  const { page } = await menuAt("#needs", [], true);
  const item = Array.from({ length: 60 }, (_, i) => `   words ${i} of the first item, a long one that goes on`).join("\n");
  const text = "Steps:\n\n1. First, which is long:\n" + item + "\n2. Second.\n3. Third.";
  const { head, opened } = folded(page, text);
  assert.match(head, /<ol>\n<li>First, which is long:<br>\nwords 0 [^]*<\/li>\n<\/ol>/, "folded, the list ends at the cut");
  assert.match(opened, /<ol>\n<li>First, which is long:<br>\nwords 0 (?:[^<]|<br>)*words 59 of the first item, a long one that goes on<\/li>\n<li>Second\.<\/li>\n<li>Third\.<\/li>\n<\/ol>/, "opened, every line is in the first item and the numbering goes on");
  assert.equal((opened.match(/<ol>/g) || []).length, 1, "one list");
});
test("opening a post cut inside a fence nested in a numbered item shows the code inside that item", async () => {
  const { page } = await menuAt("#needs", [], true);
  // The diagnosis's reproduction: an 80-line fence indented four spaces under a numbered item.
  const code = Array.from({ length: 80 }, (_, i) => `    let line_${i} = ${i}; // a line of code`).join("\n");
  const text = "Two steps:\n\n1.  Run this:\n\n    ```rust\n" + code + "\n    ```\n\n2.  Then check.";
  const { head, opened } = folded(page, text);
  assert.match(head, /<li>[^]*<pre><code class="language-rust">let line_0 = 0;[^]*<\/code><\/pre>/, "folded, the code is code in the item");
  assert.match(opened, /<ol>\n<li>\n<p>Run this:<\/p>\n<pre><code class="language-rust">let line_0 = 0;[^<]*line_79 = 79; \/\/ a line of code\n<\/code><\/pre>\n<\/li>\n<li>\n<p>Then check\.<\/p>\n<\/li>\n<\/ol>/, "opened, one code block in the first item, then the second item");
  assert.doesNotMatch(head + opened, /<p>let line_/, "no code line is drawn as prose, flush left");
  assert.equal((opened.match(/let line_\d+ =/g) || []).length, 80, "every line once");
});
test("opening a post cut inside a quote shows the rest quoted", async () => {
  const { page } = await menuAt("#needs", [], true);
  const quote = Array.from({ length: 60 }, (_, i) => `> quoted line ${i}, which the role copied from the log`).join("\n");
  const text = "They wrote:\n\n" + quote + "\n\nMy answer.";
  const { head, opened } = folded(page, text);
  assert.match(head, /<blockquote>\n<p>quoted line 0,[^]*<\/p>\n<\/blockquote>/, "folded, the quote ends at the cut");
  assert.match(opened, /<blockquote>\n<p>quoted line 0,(?:[^<]|<br>)*quoted line 59, which the role copied from the log<\/p>\n<\/blockquote>\n<p>My answer\.<\/p>/, "opened, every line is in one quote");
  assert.doesNotMatch(opened, /&gt; quoted|<\/blockquote>[^]*quoted line/, "no quoted line is outside the quote");
});

/* ---------- Console 54: quoting a part of a post ---------- */
/* An element inside post `pid` (none when null); one post is one element, as on a page. */
const postEls = new Map();
const inPost = pid => ({ nodeType: 1, closest: s => s !== "#posts .post" || pid == null ? null : postEls.get(pid) || postEls.set(pid, { dataset: { pid: String(pid) } }).get(pid) });
/* A selection of `text` from post `from` to post `to` (one post when `to` is left out), its box at `rect`. */
function select(page, text, from, to = from, rect = { top: 300, bottom: 320, left: 50, width: 100 }) {
  const node = pid => ({ nodeType: 3, parentElement: inPost(pid) });
  const sel = { isCollapsed: !text, rangeCount: text ? 1 : 0, cleared: false, toString: () => text, anchorNode: node(from), focusNode: node(to),
    getRangeAt: () => ({ getBoundingClientRect: () => rect }), removeAllRanges() { this.cleared = true; this.isCollapsed = true; this.rangeCount = 0; } };
  page.document.getSelection = () => sel;
  page.fire("selectionchange", {});
  return sel;
}


test("selecting text in one post shows Quote, below the selection at 390px and above it at 1280px; over two posts, or no text, none", async () => {
  for (const wide of [false, true]) {
    const at = wide ? "1280px" : "390px", clock = fakeClock();
    const { page } = await menuAt("#needs/topic/10", [], wide, clock);
    box(page, 10, "");
    const q = page.el("#quote");
    select(page, "the same user", 12);
    assert.equal(q.hidden, false, `${at}: Quote shows`);
    const top = parseFloat(q.style.top);
    if (wide) assert.ok(q.dataset.side === "above" && top + 44 <= 300, `${at}: above the selection: ${q.style.top}`);
    else assert.ok(q.dataset.side === "below" && top >= 320, `${at}: below the selection: ${q.style.top}`);
    assert.ok(parseFloat(q.style.left) >= 16, `${at}: inside the page's gutter`);
    select(page, "one approval.\n\nYes, drop", 12, 13);
    clock.advance(300);
    assert.equal(q.hidden, true, `${at}: a selection over two posts shows none`);
    select(page, "the same user", 12); select(page, "   ", 12); clock.advance(300);
    assert.equal(q.hidden, true, `${at}: a selection of no text shows none`);
    select(page, "the same user", 12); select(page, "Surveyor put this", 11); clock.advance(300);
    assert.equal(q.hidden, true, `${at}: an event line is not quoted`);
    select(page, "outside", null); clock.advance(300);
    assert.equal(q.hidden, true, `${at}: text outside the posts shows none`);
  }
  // Direct: offered on a post of the thread the box replies to, and not on the Direct page, where the box starts a thread.
  const { page } = await menuAt("#dm/coordinator/topic/90", [], true);
  const pid = page.run(`data["topics/90"].posts.find(p => p.kind !== "event").id`);
  box(page, 90, "");
  select(page, "a word", pid);
  assert.equal(page.el("#quote").hidden, false, "in Direct, on a post of the thread the box replies to");
  page.el("#quote").hidden = true;
  box(page, "dm.coordinator", "");
  select(page, "a word", pid);
  assert.equal(page.el("#quote").hidden, true, "not where the box does not reply to that post's thread");
});

test("Quote writes > lines and an empty line after what is in the box, focuses it and sets reply_to; two quotes give one reply answering the second", async () => {
  const posts = [];
  const { page } = await menuAt("#needs/topic/10", posts, true);
  const ta = box(page, 10, "First, my own words.");
  ta.focused = 0;
  const sel = select(page, "The prompt proves\nyour device", 12);
  await page.click({ dataset: { quote: "sel" } });
  assert.equal(ta.value, "First, my own words.\n\n> The prompt proves\n> your device\n\n");
  assert.ok(ta.focused >= 1, "the box takes focus");
  assert.ok(sel.cleared, "the selection is cleared");
  assert.equal(page.run("state.sel"), 12);
  assert.match(page.el(".ctop").innerHTML, /Replying to Design: /);
  assert.equal(page.run(`draft.get("10")`), ta.value, "the draft keeps it");
  ta.value += "Agreed with that.";
  select(page, "Fine by me.", 15);
  await page.click({ dataset: { quote: "sel" } });
  assert.equal(ta.value, "First, my own words.\n\n> The prompt proves\n> your device\n\nAgreed with that.\n\n> Fine by me.\n\n");
  assert.equal(page.run("state.sel"), 15, "the reply answers the post of the last part quoted");
  await page.click({ dataset: { send: "10" }, disabled: false });
  assert.deepEqual(posts, [["api/topics/10/reply", { text: "First, my own words.\n\n> The prompt proves\n> your device\n\nAgreed with that.\n\n> Fine by me.", reply_to: 15, tags: [], cc: [] }, false]]);
});

test("Reply on a whole post keeps what is in the box", async () => {
  const { page } = await menuAt("#needs/topic/10", [], true);
  const ta = box(page, 10, "> Fine by me.\n\nWhat I think");
  await page.click({ dataset: { replyto: "12" } });
  assert.equal(ta.value, "> Fine by me.\n\nWhat I think");
  assert.equal(page.run("state.sel"), 12);
  await page.click({ dataset: { sel: "14" } });
  assert.equal(ta.value, "> Fine by me.\n\nWhat I think");
  assert.equal(page.run("state.sel"), 14);
});

test("a quote past 2,000 bytes as written is cut to at most 2,000 ending > …: at a line end, or in one long line at a whole character", async () => {
  const { page } = await menuAt("#needs", [], true);
  const cut = t => page.run(`quoteBlock(${JSON.stringify(t)})`);
  const bytes = s => Buffer.byteLength(s);
  const whole = s => !/�|[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/.test(s);
  assert.equal(cut("a\nb"), "> a\n> b");
  // Exactly 2,000 bytes as written is kept whole.
  const fits = "é".repeat(999);   // "> " + 1,998 bytes
  assert.equal(bytes(cut(fits)), 2000); assert.ok(!cut(fits).endsWith("> …"));
  // Many lines of multi-byte text: cut at the last line end that leaves room for "> …".
  const line = "Ünïcödé ✓ 日本 😀";
  const lines = Array.from({ length: 200 }, (_, i) => `${i} ${line}`);
  const q = cut(lines.join("\n")), kept = q.split("\n");
  assert.ok(bytes(q) <= 2000, `at most 2,000 bytes: ${bytes(q)}`);
  assert.equal(kept.pop(), "> …");
  assert.deepEqual(kept, lines.slice(0, kept.length).map(l => "> " + l), "whole lines, each a > line");
  assert.ok(bytes(kept.concat("> " + lines[kept.length], "> …").join("\n")) > 2000, "the last line end that leaves room");
  assert.ok(whole(q));
  // One long line: cut at a whole character, for 2-, 3- and 4-byte characters at every alignment.
  for (const ch of ["é", "日", "😀"]) for (const pad of ["", "a", "ab", "abc"]) {
    const t = pad + ch.repeat(1200), c = cut(t), [first, last, more] = c.split("\n");
    assert.ok(bytes(c) <= 2000 && last === "> …" && more === undefined, `${ch}${pad}: one cut line and > …`);
    assert.ok(whole(c), `${ch}${pad}: no character split`);
    assert.ok(("> " + t).startsWith(first), `${ch}${pad}: the start of the line`);
    assert.ok(bytes(c) + bytes(ch) > 2000, `${ch}${pad}: the last whole character that leaves room`);
  }
  // A short first line and then one long line: the line end is the cut.
  assert.equal(cut("short\n" + "日".repeat(1000)), "> short\n> …");
});

test("from 900px a right click anywhere on a post opens its menu at the pointer, with Quote only while text of the post is selected; the sheet has the same rows (Quote too)", async () => {
  for (const wide of [true, false]) {
    const at = wide ? "1280px" : "390px";
    const { page } = await menuAt("#needs/topic/10", [], wide);
    const ta = box(page, 10, "");
    select(page, "Written up as a design change.", 14);
    focusPost(page, 14);
    assert.ok(page.key("ContextMenu").prevented, `${at}: the menu key opens the post's menu`);
    if (!wide) { assert.deepEqual(sheetActions(page), ["Quote", "Reply", "Copy text", "Copy link", "Cancel"], at); page.el("#sheet").close(); continue; }
    assert.deepEqual(menuRows(page), ["Quote Q", "Reply R", "Copy text Ctrl+C", "Copy link"], at);
    page.key("Escape");
    // Shift+F10 is the menu key's twin; the Quote it offers writes the selection.
    select(page, "Written up as a design change.", 14);
    focusPost(page, 14); page.key("F10", { shiftKey: true });
    await page.click({ dataset: { quote: "sheet" } });
    assert.equal(menuRows(page), null, "Quote closes the menu");
    assert.equal(ta.value, "> Written up as a design change.\n\n");
    assert.equal(page.run("state.sel"), 14);
    // A right click on the selected text, with focus elsewhere: the menu at the pointer.
    select(page, "Fine by me.", 15);
    page.document.activeElement = null;
    const m = page.el("#pmenu");
    Object.assign(m, { offsetWidth: 200, offsetHeight: 160 });
    Object.assign(page.ctx.window, { innerWidth: 1280, innerHeight: 800 });
    assert.ok(page.fire("contextmenu", { target: inPost(15), clientX: 300, clientY: 200 }).prevented, "the right click is the page's");
    assert.deepEqual(menuRows(page), ["Quote Q", "Reply R", "Copy text Ctrl+C", "Copy link"]);
    assert.deepEqual([m.style.left, m.style.top], ["300px", "200px"], "at the pointer");
    assert.ok(!page.el("#sheet").open, "no dialog");
    // Over another post, or with nothing selected, the menu has no Quote.
    assert.ok(page.fire("contextmenu", { target: inPost(12), clientX: 1250, clientY: 780 }).prevented, "a right click on another post");
    assert.deepEqual(menuRows(page), ["Reply R", "Copy text Ctrl+C", "Copy link"]);
    assert.deepEqual([m.style.left, m.style.top], ["1050px", "620px"], "kept inside the window");
    select(page, "", 15);
    assert.ok(page.fire("contextmenu", { target: inPost(15), clientX: 10, clientY: 10 }).prevented, "a right click with nothing selected");
    assert.deepEqual(menuRows(page), ["Reply R", "Copy text Ctrl+C", "Copy link"]);
    // Outside a post the browser keeps its own menu; a press outside closes the post's.
    assert.ok(!page.fire("contextmenu", { target: inPost(null), clientX: 10, clientY: 10 }).prevented, "a right click outside a post");
    page.fire("mousedown", { target: { closest: () => null } });
    assert.equal(menuRows(page), null, "a click outside closes it");
    page.fire("contextmenu", { target: inPost(12), clientX: 10, clientY: 10 });
    page.fire("scroll", { target: page.document });
    assert.equal(menuRows(page), null, "scrolling the thread closes it");
  }
});

test("a post's menu is placed at the pointer or under ⋯, and kept 8px inside the window at each corner", async () => {
  const page = await at("#needs");
  const place = (a, w = 200, h = 160) => JSON.parse(page.run(`JSON.stringify(placeMenu(${JSON.stringify(a)}, ${w}, ${h}, 1280, 800))`));
  assert.deepEqual(place({ x: 300, y: 200 }), { left: 300, top: 200 }, "at the pointer");
  assert.deepEqual(place({ x: 2, y: 3 }), { left: 8, top: 8 }, "top left");
  assert.deepEqual(place({ x: 1275, y: 4 }), { left: 1072, top: 8 }, "top right: it opens to the pointer's left");
  assert.deepEqual(place({ x: 3, y: 790 }), { left: 8, top: 630 }, "bottom left: it opens above the pointer");
  assert.deepEqual(place({ x: 1279, y: 799 }), { left: 1072, top: 632 }, "bottom right");
  assert.deepEqual(place({ x: 600, y: 400 }, 1400, 900), { left: 8, top: 8 }, "a menu larger than the window starts at its top left");
  const dots = { top: 100, bottom: 128, left: 900, right: 930 };
  assert.deepEqual(place({ under: dots }), { left: 730, top: 132 }, "under ⋯, its right edge at ⋯'s");
  assert.deepEqual(place({ under: { ...dots, top: 700, bottom: 728 } }), { left: 730, top: 536 }, "above ⋯ when there is no room under it");
});

test("Q, R and ⌘C act only while a post's menu is open (D-389-1)", async () => {
  const { page, copied } = await menuAt("#needs/topic/10", [], true);
  strict(page, "#pmenu");
  box(page, 10, "");
  const clicks = sel => page.el(sel).clicked || 0;
  // The menu closed: a focused post takes none of them.
  focusPost(page, 14);
  for (const [k, mods] of [["q", {}], ["c", { metaKey: true }], ["c", { ctrlKey: true }]]) assert.ok(!page.key(k, mods).prevented, `${k} with the menu closed`);
  assert.equal(clicks("[data-copy]") + clicks("[data-quote]"), 0);
  assert.deepEqual(copied, [], "⌘C with the menu closed is the browser's");
  // The menu open: each does what its row does.
  for (const [k, mods, sel] of [["r", {}, "[data-replyto]"], ["R", {}, "[data-replyto]"], ["c", { metaKey: true }, "[data-copy]"], ["c", { ctrlKey: true }, "[data-copy]"]]) {
    focusPost(page, 14); page.key("ContextMenu");
    const was = clicks(sel);
    assert.ok(page.key(k, mods).prevented, `${k} in the menu`);
    assert.equal(clicks(sel), was + 1, `${k} presses ${sel}`);
    page.key("Escape");
  }
  focusPost(page, 14); page.key("ContextMenu");
  assert.ok(!page.key("q").prevented, "Q with no Quote row does nothing");
  assert.equal(clicks("[data-quote]"), 0);
  page.key("Escape");
  select(page, "Written up as a design change.", 14);
  focusPost(page, 14); page.key("ContextMenu");
  assert.ok(page.key("q").prevented);
  assert.equal(clicks("[data-quote]"), 1, "Q presses Quote");
  // While the menu is open no other key reaches the page: j does not move through the list, Escape leaves the thread open.
  page.key("Escape");
  assert.equal(page.run("state.open && state.open.id"), "10");
});

test("Copy link copies the thread's address with /post/<id>; opening that address opens the thread at the post, marked for 2 seconds", async () => {
  const { page, copied } = await menuAt("#w/identities/topic/10", [], true);
  await page.click({ dataset: { copylink: "14" } }); await settle();
  assert.deepEqual(copied, ["https://yard.example/#w/identities/topic/10/post/14"]);
  assert.equal(page.run("JSON.stringify(parseRoute('#w/identities/topic/10/post/14'))"), JSON.stringify({ view: "w/identities", open: { kind: "topic", id: "10", post: 14 } }));
  assert.equal(page.run("routeOf('w/identities', parseRoute('#w/identities/topic/10/post/14').open)"), "w/identities/topic/10", "the thread is the same thread");
  const clock = fakeClock();
  const opened = boot({ fixtures: false, fetch: live([]), hash: "#needs/topic/10/post/14", wide: true, globals: { setTimeout: clock.setTimeout, clearTimeout: clock.clearTimeout } });
  let went = null;
  opened.el("#post-14").scrollIntoView = o => { went = o; };
  await settle();
  assert.deepEqual(JSON.parse(JSON.stringify(went)), { block: "center" }, "the thread is scrolled to the post");
  assert.equal(opened.run("state.marked && state.marked.id"), 14);
  opened.run("renderOpen(false)");
  assert.match(opened.el("#posts").innerHTML, /<article class="post marked" id="post-14"/, "the post is marked, and a redraw keeps the mark");
  clock.advance(1999);
  assert.equal(opened.run("state.marked && state.marked.id"), 14, "still marked before 2 seconds");
  clock.advance(1);
  assert.equal(opened.run("state.marked"), null, "unmarked at 2 seconds");
  opened.run("renderOpen(false)");
  assert.doesNotMatch(opened.el("#posts").innerHTML, /class="post marked"/);
  // The address of another post while the thread is open goes to that post.
  opened.go("needs/topic/10/post/12");
  assert.equal(opened.run("state.marked && state.marked.id"), 12);
});

test("a post's address whose post the thread does not hold opens the thread at its top with no mark and says so; a thread not found shows what its own address does (D-389-1)", async () => {
  const page = boot({ fixtures: false, fetch: live([]), hash: "#needs/topic/10/post/9999", wide: true });
  await settle();
  assert.equal(page.run("state.open && state.open.id"), "10", "the thread opens");
  assert.equal(page.el("#toast").textContent, "That post is not in this thread.");
  assert.equal(page.run("state.marked"), null, "no mark");
  assert.equal(page.run("state.jump"), null);
  const gone = boot({ fixtures: false, fetch: live([]), hash: "#needs/topic/424242/post/3", wide: true });
  const plain = boot({ fixtures: false, fetch: live([]), hash: "#needs/topic/424242", wide: true });
  await settle();
  assert.match(plain.el("#thread").innerHTML, /Could not load: HTTP 404/);
  assert.equal(gone.el("#thread").innerHTML, plain.el("#thread").innerHTML, "the same page as the thread's own address");
  assert.notEqual(gone.el("#toast").textContent, "That post is not in this thread.");
});

/* ---------- review round 3 ---------- */
test("a draft of picks only is restored when the thread is opened from another starting place", async () => {
  const posts = [];
  const page = await liveAt("#needs/new/thread", posts);
  const ta = typeIn(page, boxNow(page, "new"), "#");
  await page.click({ dataset: { chan: "identities" } });
  typeIn(page, ta, "@");
  await page.click({ dataset: { tag: "design" } });
  page.go("w/eval"); await settle();
  page.go("w/eval/new/thread"); await settle();
  assert.equal(page.run(`draft.get("new")`), "#identities @design ", "not the channel's own start");
  typeIn(page, boxNow(page, "new"), "Hi");
  assert.deepEqual((await sentBy(page, posts, "new")).map(b => [b.work, b.tags]), [["identities", ["design"]]]);
});

test("a pasted @ opens no panel and a name typed after it is plain text", async () => {
  const posts = [];
  const page = await liveAt("#needs/topic/10", posts);
  const ta = boxNow(page, 10);
  ta.value += "@"; ta.selectionStart = ta.value.length; page.input(ta, "@", "insertFromPaste");
  assert.equal(page.run("state.panel"), null);
  typeIn(page, ta, "surveyor ");
  assert.deepEqual((await sentBy(page, posts, 10)).map(b => b.tags), [[]]);
});

test("Ask <role> makes the role the one tagged, over an old tag, a copy of it, and a quote already there", async () => {
  const posts = [];
  const page = await liveAt("#needs/new/thread", posts);
  const quote = "> A card\n\n";
  editTo(page, boxNow(page, "new"), quote);
  typeIn(page, page.el("#reply-text"), "@");
  await page.click({ dataset: { tag: "flywheel" } });
  typeIn(page, page.el("#reply-text"), "and @");
  await page.click({ dataset: { cc: "design" } });
  page.go("needs"); await settle();
  await page.click({ dataset: { ask: "design", asked: "A card" } });
  page.go(page.ctx.location.hash); await settle();
  assert.equal(page.run(`draft.get("new")`), `${quote}@design and `);
  boxNow(page, "new");
  assert.deepEqual((await sentBy(page, posts, "new")).map(b => [b.to, b.tags, b.cc]), [["design", [], []]]);
});

test("Ctrl+Enter or Cmd+Enter with the panel open sends; plain Enter picks the marked row", async () => {
  const posts = [];
  const page = await liveAt("#needs/topic/10", posts);
  const ta = typeIn(page, boxNow(page, 10), "x @");
  page.document.activeElement = ta;
  for (const mods of [{ ctrlKey: true }, { metaKey: true }]) {
    const act = page.run(`keyAction({ key: "Enter", ctrlKey: ${!!mods.ctrlKey}, metaKey: ${!!mods.metaKey} }, { typing: true, composer: true, panel: true })`);
    assert.equal(act, "send");
  }
  assert.equal(page.run(`keyAction({ key: "Enter" }, { typing: true, composer: true, panel: true })`), "panelpick");
});

test("a finished (hidden) channel is in the # panel only once letters are typed, resolves by slug, and is not in the left column", async () => {
  const posts = [];
  const page = await liveAt("#needs/new/thread", posts);
  page.run(`data.nav.works.push({ slug: "old-thing", name: "Old thing", kind: "work", hidden: true, unread: 0, open: 0, needs_you: 0, waiting: false })`);
  page.run("renderNav()");
  assert.doesNotMatch(page.el("#nav").innerHTML, /old-thing/, "the left column draws only rows that are not hidden");
  const ta = typeIn(page, boxNow(page, "new"), "#");
  assert.ok(!rowsOf(page).includes("old-thing"));
  typeIn(page, ta, "old-thing ");
  assert.equal(ta.value, "#old-thing ");
  typeIn(page, ta, "x");
  assert.deepEqual((await sentBy(page, posts, "new")).map(b => b.work), ["old-thing"]);
});

/* ---------- a channel as a chat (console-api.md ticket 31) ---------- */
/* The page's boxes, measured: an 800px window whose page scrolls, a header to 60px and the box from 700px. `entries` are
   the chat's entries, each { top, bottom, unread }. */
function measured(page, entries = []) {
  page.ctx.window.getComputedStyle = () => ({ overflowY: "visible" });
  page.ctx.window.innerHeight = 800;
  const se = { scrollTop: 0, scrollHeight: 5000, clientHeight: 800 };
  page.document.scrollingElement = se;
  for (const sel of ["#thread > header"]) page.el(sel).getBoundingClientRect = () => ({ top: 0, bottom: 60 });
  for (const sel of ["#thread .composer", "#thread .composer, #thread > .archbar"]) page.el(sel).getBoundingClientRect = () => ({ top: 700, bottom: 800 });
  const rows = entries.map((e, i) => {
    const t = { focused: 0, focus() { this.focused++; } };
    return { ...e, id: "", dataset: { row: String(i) }, scrolled: 0, t, scrollIntoView() { this.scrolled++; },
      getBoundingClientRect() { return { top: this.top, bottom: this.bottom, height: this.bottom - this.top }; },
      querySelector(sel) { return sel === ".t.unread" ? (this.unread ? t : null) : sel === ".t" ? t : null; } };
  });
  for (const sel of ["#thread #chat-posts", "#thread #posts, #thread #chat-posts"]) {   // the stub page holds one element per selector
    const posts = page.el(sel);
    posts.getClientRects = () => [1];
    posts.querySelectorAll = () => rows;
    posts.querySelector = q => q === ".trow, .empty" ? rows[0] || null : null;
  }
  page.el("#thread #reply-text").getClientRects = () => [];   // the box is not measured here
  return { se, rows };
}
/* The chat's entries as last drawn: a whole drawing writes the column, a redraw only the entries. */
const chatNow = page => page.el("#chat-posts").innerHTML || page.el("#thread").innerHTML;
const entryOf = (html, id) => (html.match(new RegExp(`<div class="trow entry[^"]*" data-row="${id}">[\\s\\S]*?(?=<div class="trow entry|<p class="day"|$)`)) || [""])[0];
const listOf = (id, extra = {}) => ({ ...fixture("threads.json").topics.find(t => t.id === id), ...extra });

test("fixtures in started order page 30 roots at a time below before, oldest first within the page", async () => {
  const page = boot({ fixtures: true, fetch: down });
  const all = JSON.stringify({ topics: Array.from({ length: 45 }, (_, i) => ({ ...listOf(10), id: 100 + i, state: i % 3 ? "open" : "closed", work: "identities" })) });
  const first = JSON.parse(page.run(`fixtureThreads("topics?work=identities&state=any&order=started", ${JSON.stringify(all)})`));
  assert.equal(first.topics.length, 30);
  assert.deepEqual(first.topics.map(t => t.id), Array.from({ length: 30 }, (_, i) => 115 + i), "the newest 30, oldest first");
  assert.equal(first.next_before, 115);
  const second = JSON.parse(page.run(`fixtureThreads("topics?work=identities&state=any&order=started&before=115", ${JSON.stringify(all)})`));
  assert.deepEqual(second.topics.map(t => t.id), Array.from({ length: 15 }, (_, i) => 100 + i));
  assert.equal(second.next_before, null);
  assert.ok(first.topics.concat(second.topics).some(t => t.state === "closed"), "done threads are listed too");
});

test("a channel and a role's page show one entry per thread, open or done, in started order with day lines, and open at the newest", async () => {
  const urls = [];
  const page = boot({ fixtures: true, wide: true, hash: "#w/identities", fetch: async url => { urls.push(String(url)); return fromFixtures(url); } });
  const { se } = measured(page);
  await settle();
  assert.equal(page.run("listSource()"), "topics?work=identities&state=any&order=started");
  assert.equal(page.el("#app").dataset.view, "pane", "the chat takes the list and thread columns");
  const html = page.el("#thread").innerHTML;
  assert.deepEqual([...html.matchAll(/<div class="trow entry[^"]*" data-row="(\d+)"/g)].map(m => Number(m[1])), [10, 75, 80, 85], "every thread of the channel, by its root's id");
  assert.match(entryOf(html, 80), /class="trow entry is-done"/);
  assert.match(entryOf(html, 80), /<span class="etag done">Done<\/span>/);
  const days = [...html.matchAll(/<p class="day" role="separator">([^<]+)<\/p>/g)].map(m => m[1]);
  assert.equal(days.length, 1 + [10, 75, 80, 85].map(id => listOf(id).at).filter((at, i, a) => i && page.run(`dayKey(${at}) !== dayKey(${a[i - 1]})`)).length, "a line before the first entry and wherever the day changes");
  assert.equal(days[0], page.run(`dayLabel(${listOf(10).at})`));
  assert.ok(html.indexOf('<p class="day"') < html.indexOf('data-row="10"'));
  assert.equal(se.scrollTop, se.scrollHeight, "it opens at the newest");
  assert.match(html, /<form class="composer" data-composer="chan\.identities"/, "the box at the foot");
  // A role's page is a channel of the same shape.
  const dm = boot({ fixtures: true, wide: true, hash: "#dm/coordinator", fetch: fromFixtures });
  const m = measured(dm);
  await settle();
  assert.match(entryOf(dm.el("#thread").innerHTML, 90), /<b>You<\/b> <time>[^<]+<\/time>/);
  assert.equal(m.se.scrollTop, m.se.scrollHeight);
  // General is one too.
  const general = await at("#general");
  assert.equal(general.run("listSource()"), "topics?general=1&state=any&order=started");
  assert.match(general.el("#thread").innerHTML, /data-row="70"/);
});

test("from 900px a channel's entries stand in the list column beside its open thread, the open one marked", async () => {
  const page = await at("#w/identities/topic/10");
  assert.equal(page.el("#app").dataset.view, "threads");
  const list = page.el("#list").innerHTML;
  assert.match(list, /<h2 id="list-title">Identities<\/h2>/);
  assert.match(list, /data-open="topic" data-id="10" aria-current="true"/);
  assert.match(list, /data-row="80"/);
  assert.match(page.el("#thread").innerHTML, /id="post-/, "the thread on the right");
});

test("an entry shows the root text, cut with Show more, and the reply line with count, marks and last time", async () => {
  const page = await at("#w/identities");
  const html = page.el("#thread").innerHTML, t10 = listOf(10), t85 = listOf(85);
  const e10 = entryOf(html, 10);
  assert.ok(e10.includes(`<b>${page.run(`nameOf(${JSON.stringify(t10.from)})`)}</b> <time>${page.run(`when(${t10.at})`)}</time>`), "who started it and when");
  assert.ok(e10.includes(`data-role="${t10.from}"`), "with its mark");
  assert.ok(e10.includes(page.run(`mdHtml(${JSON.stringify(t10.root_text)}, null, "etext")`)), "the root's text, as Markdown");
  const line = e10.match(/<span class="rl[^"]*">[\s\S]*?<\/span><\/span>(?=<\/span>|<\/div>|<i|<span class="eact")/)[0];
  assert.deepEqual([...line.matchAll(/data-role="([a-z]+)"/g)].map(m => m[1]), t10.repliers, "the marks of the roles that replied, latest first");
  assert.match(line, /<span class="rn">8 replies<\/span> <span class="rt">last [^<]+<\/span>/);
  assert.ok(line.includes(`last ${page.run(`when(${t10.last_at})`)}`), "the time of the last reply");
  assert.match(entryOf(html, 75), /<span class="rn">2 replies<\/span>/);
  assert.doesNotMatch(entryOf(html, 85), /class="rl/, "a thread with no reply has no reply line");
  // Cut at 600 bytes, with Show more; Show more shows the whole root from the thread's read, and Show less cuts it again.
  const e85 = entryOf(html, 85);
  assert.ok(t85.root_more && Buffer.byteLength(t85.root_text) <= 600);
  assert.ok(e85.includes(page.run(`mdHtml(${JSON.stringify(t85.root_text)}, null, "etext")`)), "the cut root, as Markdown");
  assert.doesNotMatch(e85.match(/<div class="etext md">[\s\S]*?<\/div>/)[0].replace(/<[^>]+>/g, "").trim(), /…$/, "a cut entry ends with no …");
  assert.match(e85, /<button type="button" class="showmore" data-whole="85" aria-expanded="false">Show more<\/button>/);
  await page.click({ dataset: { whole: "85" } });
  const whole = entryOf(chatNow(page), 85), full = fixture("threads/85.json").posts[0].text;
  assert.ok(whole.includes(page.run(`mdHtml(${JSON.stringify(full)}, null, "etext")`)), "the whole root, as Markdown");
  assert.match(whole, /aria-expanded="true">Show less</);
  await page.click({ dataset: { whole: "85" } });
  assert.match(entryOf(chatNow(page), 85), />Show more</);
  assert.doesNotMatch(e10, /showmore/, "a root that was not cut has no Show more");
  assert.match(e10, /<span class="rowacts"><button[^>]*data-mute="10"[^>]*>[\s\S]*?<\/button><\/span>/, "an open entry has Mute alone on hover and focus");
  assert.doesNotMatch(e10, /data-done/, "and no Done");
  assert.doesNotMatch(entryOf(html, 80), /data-done|rowacts/, "a done entry has no row actions");
});

/* A root with bold, a list, a quote and inline code; the cut ends inside a bold marker. */
const MD_ROOT = "Status: **bold** and `code`\n\n- one\n- two\n\n> quoted\n\nSee [the doc](https://example.com/doc)";
const MD_CUT = "Status: **bold** and `code`\n\n- one\n- two\n\n> quoted\n\nand **unclosed";
test("an entry draws its root as Markdown, as a thread's post does, cut and whole, with no button holding a block or a link", async () => {
  const page = await at("#w/identities");
  const d = `data["topics?work=identities&state=any&order=started"].topics`;
  page.run(`Object.assign(${d}.find(t => t.id === 85), { root_text: ${JSON.stringify(MD_CUT)}, root_more: true }); renderPane()`);
  const post = page.run(`mdHtml(${JSON.stringify(MD_ROOT)}, null, "text")`);
  assert.match(post, /<strong>bold<\/strong>[\s\S]*<code>code<\/code>[\s\S]*<ul>[\s\S]*<blockquote>[\s\S]*<a href="https:\/\/example.com\/doc"/, "what a thread's post draws");
  const cut = entryOf(chatNow(page), 85);
  assert.ok(cut.includes(page.run(`mdHtml(${JSON.stringify(MD_CUT)}, null, "etext")`)), "the cut root through the post's renderer");
  assert.match(cut, /<strong>bold<\/strong>[\s\S]*<ul>[\s\S]*<blockquote>/);
  assert.match(cut, /and \*\*unclosed<\/p>/, "a marker left open by the cut is drawn as markdown-it gives it");
  assert.doesNotMatch(cut.match(/<div class="etext md">[\s\S]*?<\/div>/)[0], /…/, "no … after the cut");
  assert.match(cut, />Show more<\/button>/);
  await page.click({ dataset: { whole: "85" } });
  page.run(`data["topics/85"].posts[0].text = ${JSON.stringify(MD_ROOT)}; renderPane()`);
  const whole = entryOf(chatNow(page), 85);
  assert.ok(whole.includes(post.replace('class="text md"', 'class="etext md"')), "the whole root as the thread's post draws it");
  for (const html of [cut, whole, chatNow(page)])
    for (const b of html.match(/<button[\s\S]*?<\/button>/g)) assert.doesNotMatch(b, /<(p|div|ul|ol|li|blockquote|pre|table|h[1-6]|a)[\s>]/, "a button holds no block or link: " + b);
});

test("a press on an entry's text opens the thread; a press on a link in it is left to the link", async () => {
  const page = await at("#w/identities");
  await page.press({ ".ew": { dataset: { entry: "85" } } });
  assert.equal(page.ctx.location.hash, "w/identities/topic/85", "the text opens its thread");
  page.go(page.ctx.location.hash); await settle();
  const before = page.ctx.location.hash;
  await page.click({ dataset: {}, getAttribute: () => "https://example.com/doc" });
  assert.equal(page.ctx.location.hash, before, "a link opens nothing in the page");
  page.ctx.window.getSelection = () => "selected words";
  await page.press({ ".ew": { dataset: { entry: "10" } } });
  assert.equal(page.ctx.location.hash, before, "a press that selected text opens nothing");
});

test("the needs you tag and the bold reply line follow the reads; a done entry has neither", async () => {
  const page = await at("#w/identities");
  const html = () => chatNow(page), redraw = js => page.run(`${js}; renderPane()`);
  assert.match(entryOf(html(), 10), /<span class="etag ask">needs you<\/span>/, "the owner owes in 10");
  assert.doesNotMatch(entryOf(html(), 85), /needs you/, "design owes in 85");
  assert.match(entryOf(html(), 10), /<span class="rl new">[\s\S]*<i class="udot" aria-hidden="true"><\/i><span class="sr">\. New replies<\/span>/, "10 is unread");
  assert.match(entryOf(html(), 75), /<span class="rl">/, "75 is read");
  const d = `data["topics?work=identities&state=any&order=started"].topics`;
  redraw(`${d}.find(t => t.id === 10).owes = ["design"]; ${d}.find(t => t.id === 10).unread = false; ${d}.find(t => t.id === 75).unread = true`);
  assert.doesNotMatch(entryOf(html(), 10), /needs you|rl new|udot/);
  assert.match(entryOf(html(), 75), /<span class="rl new">/);
  redraw(`Object.assign(${d}.find(t => t.id === 80), { owes: ["owner"], unread: true })`);
  assert.doesNotMatch(entryOf(html(), 80), /needs you|rl new|udot/, "a done entry is never unread or tagged");
  // A thread with no reply that holds an unread root shows the dot by the name.
  redraw(`${d}.find(t => t.id === 85).unread = true`);
  assert.match(entryOf(html(), 85), /<span class="eh">[\s\S]*<i class="udot" aria-hidden="true"><\/i><span class="sr">\. New<\/span><\/span>/);
});

test("the new-replies button counts unread entries off screen and steps to each in turn", async () => {
  const page = boot({ fixtures: true, wide: true, hash: "#w/identities", fetch: fromFixtures });
  const { rows } = measured(page, [
    { top: -900, bottom: -800, unread: true }, { top: -500, bottom: -400, unread: true }, { top: -300, bottom: -200, unread: false },
    { top: 200, bottom: 300, unread: true }, { top: 900, bottom: 1000, unread: true }]);
  await settle();
  const b = page.el("#thread [data-unread-step]");
  page.run("syncNewReplies()");
  assert.equal(b.hidden, false);
  assert.equal(b.textContent, "3 threads with new replies", "two above the screen and one below; the one on screen does not count");
  await page.click({ dataset: { unreadStep: "" } });
  assert.deepEqual(rows.map(r => r.scrolled), [0, 1, 0, 0, 0], "the nearest above first");
  assert.equal(rows[1].t.focused, 1);
  Object.assign(rows[1], { top: 300, bottom: 400 });   // it is now on screen
  await page.click({ dataset: { unreadStep: "" } });
  assert.deepEqual(rows.map(r => r.scrolled), [1, 1, 0, 0, 0], "then the next above");
  Object.assign(rows[0], { top: 100, bottom: 200 });
  page.run("syncNewReplies()");
  assert.equal(b.textContent, "1 thread with new replies");
  await page.click({ dataset: { unreadStep: "" } });
  assert.deepEqual(rows.map(r => r.scrolled), [1, 1, 0, 0, 1], "then the one below");
  Object.assign(rows[4], { top: 500, bottom: 600 });
  page.run("syncNewReplies()");
  assert.equal(b.hidden, true, "none off screen: no button");
});

test("the new-replies button visits each unread entry once, below as well as above, before it wraps", async () => {
  const page = boot({ fixtures: true, wide: true, hash: "#w/identities", fetch: fromFixtures });
  const { rows } = measured(page, [-1400, -900, -400, 900].map(top => ({ top, bottom: top + 100, unread: true })));
  await settle();
  const visited = [];
  // Going to an entry puts it mid-screen and the others where they stood from it; it stays unread.
  rows.forEach((r, i) => { r.scrollIntoView = () => { visited.push(i); rows.forEach((o, j) => { o.top = 300 + (j - i) * 500; o.bottom = o.top + 100; }); }; });
  for (let i = 0; i < 6; i++) await page.click({ dataset: { unreadStep: "" } });
  assert.deepEqual(visited, [2, 1, 0, 3, 2, 1], "each once, the one below too, then round again from the nearest above");
});

test("the box at the foot starts a thread in that channel, in General, or with that role", async () => {
  const posts = [], store = new Map();
  const page = await liveAt("#w/identities", posts, undefined, { store });
  assert.match(page.el("#thread").innerHTML, /aria-label="Start a thread in Identities"/);
  box(page, "chan.identities", "hello");
  await page.click({ dataset: { send: "chan.identities" }, disabled: false });
  assert.deepEqual(posts.pop(), ["api/topics", { text: "hello", work: "identities", to: null, tags: [], cc: [], continues: null }, false]);
  // A role picked with @ is tagged in the channel's thread; `to` stays unset with `work`.
  store.set("yard.picks.chan.identities", JSON.stringify([{ kind: "tag", name: "design", at: 0 }]));
  box(page, "chan.identities", "@design look at this");
  await page.click({ dataset: { send: "chan.identities" }, disabled: false });
  assert.deepEqual(posts.pop()[1], { text: "@design look at this", work: "identities", to: null, tags: ["design"], cc: [], continues: null });
  const general = await liveAt("#general", posts, undefined, { store });
  box(general, "general", "where does this go?");
  await general.click({ dataset: { send: "general" }, disabled: false });
  assert.deepEqual(posts.pop()[1], { text: "where does this go?", work: null, to: null, tags: [], cc: [], continues: null });
  store.set("yard.picks.general", JSON.stringify([{ kind: "tag", name: "design", at: 0 }]));
  box(general, "general", "@design one thing");
  await general.click({ dataset: { send: "general" }, disabled: false });
  assert.deepEqual(posts.pop()[1], { text: "@design one thing", work: null, to: "design", tags: [], cc: [], continues: null }, "one tagged role in General: to that role");
  const dm = await liveAt("#dm/design", posts, undefined, { store });
  box(dm, "dm.design", "just you");
  await dm.click({ dataset: { send: "dm.design" }, disabled: false });
  assert.deepEqual(posts.pop()[1], { text: "just you", work: null, to: "design", tags: [], cc: [], continues: null });
});

test("General's box and the box of a channel whose slug is general keep their own drafts and picks", async () => {
  const posts = [], store = new Map();
  const general = await liveAt("#general", posts, undefined, { store });
  assert.equal(general.run("composerCtx().id"), "general");
  box(general, "general", "for General");
  general.run(`draft.set("general", "for General")`);
  const work = await liveAt("#w/general", posts, undefined, { store });
  assert.equal(work.run("composerCtx().id"), "chan.general");
  assert.equal(work.el("#reply-text").value || "", "", "General's draft is not in the work channel's box");
  assert.equal(work.run(`draft.get("chan.general")`), "");
});

test("older entries load on scroll up, and a scroll far from the top loads nothing", async () => {
  const base = live([]), asked = [];
  const mk = (id, extra = {}) => ({ ...listOf(10), id, title: `thread ${id}`, root_text: `root ${id}`, unread: false, ...extra });
  const reply = body => ({ ok: true, status: 200, text: async () => JSON.stringify(body) });
  const page = boot({ fixtures: false, wide: true, hash: "#w/identities", fetch: async (u, o) => {
    const m = /api\/topics\?work=identities&state=any&order=started(?:&before=(\d+))?$/.exec(String(u));
    if (!m) return base(u, o);
    asked.push(m[1] || "first");
    return m[1] === "200" ? reply({ topics: [mk(150), mk(160)], next_before: null }) : reply({ topics: [mk(200), mk(210)], next_before: 200 });
  } });
  const far = { top: -3000, bottom: -2900 };
  const { rows } = measured(page, [far]);
  await settle();
  assert.match(page.el("#thread").innerHTML, /data-chat-older="200">Load older threads</);
  page.fire("scroll", {});
  await settle();
  assert.ok(asked.every(a => a === "first"), "far from the top: nothing older is asked");
  Object.assign(rows[0], { top: 0, bottom: 100 });   // the owner scrolled up to the first entry
  page.fire("scroll", {});
  await settle();
  assert.ok(asked.includes("200"), "near the top: the page before");
  const html = chatNow(page);
  assert.deepEqual([...html.matchAll(/data-row="(\d+)"/g)].map(m => Number(m[1])), [150, 160, 200, 210], "older entries above, in started order");
  assert.doesNotMatch(html, /data-chat-older/, "the oldest page reached");
  const n = asked.filter(a => a !== "first").length;
  page.fire("scroll", {});
  await settle();
  assert.equal(asked.filter(a => a !== "first").length, n, "at the oldest page a scroll asks for nothing older");
});

test("beside an open thread at 900px and over, scrolling the channel's list to the top loads older entries", async () => {
  const asked = [], base = live([]);
  const mk = (id, extra = {}) => ({ ...listOf(10), id, title: `thread ${id}`, root_text: `root ${id}`, unread: false, ...extra });
  const reply = body => ({ ok: true, status: 200, text: async () => JSON.stringify(body) });
  const page = boot({ fixtures: false, wide: true, hash: "#w/identities/topic/10", fetch: async (u, o) => {
    const m = /api\/topics\?work=identities&state=any&order=started(?:&before=(\d+))?$/.exec(String(u));
    if (!m) return base(u, o);
    asked.push(m[1] || "first");
    return m[1] === "200" ? reply({ topics: [mk(150), mk(160)], next_before: null }) : reply({ topics: [mk(200), mk(210)], next_before: 200 });
  } });
  await settle();
  assert.match(page.el("#list").innerHTML, /data-chat-older="200"/);
  page.ctx.window.getComputedStyle = () => ({ overflowY: "auto" });
  page.document.scrollingElement = { scrollTop: 0, scrollHeight: 5000, clientHeight: 800 };
  const list = page.el("#list"), chat = page.el("#list .chat"), first = page.el(".trow, .empty"), stub = page.document.querySelector;
  page.document.querySelector = sel => sel === "#thread #chat-posts" ? null : stub(sel);   // an open thread has no chat in the thread column
  chat.getClientRects = () => [1];
  Object.assign(list, { scrollTop: 3000, getBoundingClientRect: () => ({ top: 0, bottom: 800 }) });
  Object.assign(first, { getBoundingClientRect: () => ({ top: -3000, bottom: -2900 }) });
  page.fire("scroll", {});
  await settle();
  assert.ok(asked.every(a => a === "first"), "far from the top: nothing older is asked");
  first.getBoundingClientRect = () => ({ top: 0, bottom: 100 });   // scrolled up to the first entry
  page.fire("scroll", {});
  await settle();
  assert.ok(asked.includes("200"), "near the top: the page before");
  assert.match(page.el("#list").innerHTML, /data-row="150"[\s\S]*data-row="160"[\s\S]*data-row="200"/, "older entries above, in started order");
});

/* ---------- files in the page (ticket 44) ---------- */
/* An upload, a HEAD probe and every other request: uploads answered by `upload(name)`, probes by `held(id)`. */
function liveFiles(posts, { upload, held = () => true, uploads = [], hold = {} } = {}) {
  const rest = live(posts);
  return async (url, opt = {}) => {
    const u = String(url).replace("https://yard.example/", "");
    if (u === "api/files" && opt.method === "POST") {
      const name = decodeURIComponent(opt.headers["X-Yard-File-Name"]);
      uploads.push({ name, type: opt.headers["Content-Type"], body: opt.body });
      await hold[name];   // an upload the test keeps out until it releases it
      const [status, j] = upload(name);
      return { ok: status === 200, status, json: async () => j };
    }
    if (opt.method === "HEAD") { uploads.push({ head: u, redirect: opt.redirect }); const id = Number(u.split("/").pop()); return { ok: false, status: held(id) ? 0 : 404, json: async () => ({}) }; }
    return rest(url, opt);
  };
}
/* Waits for what the test names, not for a count of ticks: the condition, within a bound that says what it waited for. */
const until = async (what, cond, bound = 500) => { for (let i = 0; i < bound && !cond(); i++) await tick(); assert.ok(cond(), `timed out waiting for ${what}`); };
const idle = (page, k) => () => !page.run(`uploading(${JSON.stringify(k)})`);
const chosen = (...names) => ({ id: "attach-input", value: "C:\\fakepath", files: names.map(n => ({ name: n, size: 2048 })) });

test("the box attaches files, shows each with its name and a remove control, says why one is refused, and keeps the uploaded ones with the draft", async () => {
  const posts = [], uploads = [], store = new Map();
  const upload = name => name === "big.pdf" ? [413, { ok: false, error: "size", detail: "over the 10 MB a file may be" }] : [200, { id: 7, name, kind: "png", size: 2048 }];
  const page = await liveAt("#needs/topic/10", posts, undefined, { fetch: liveFiles(posts, { upload, uploads }), store });
  assert.match(page.el("#thread").innerHTML, /<button type="button" class="attach" data-attach><span class="lbl">Attach<\/span><\/button><label hidden>Attach files<input type="file" id="attach-input" multiple><\/label>/);
  assert.doesNotMatch(page.el("#thread").innerHTML, /accept=/, "no accept: the picker offers a file and a photo");
  await page.click({ dataset: { attach: "" } });
  assert.equal(page.el("#attach-input").clicked, 1, "Attach opens the picker");
  const input = chosen("shot é.png", "big.pdf");
  page.change(input);
  assert.equal(input.value, "", "the picker is emptied, so the same file can be picked again");
  await until("both uploads", () => uploads.filter(u => u.name).length === 2 && idle(page, "10")());
  assert.deepEqual(uploads.map(u => [u.name, u.type]), [["shot é.png", "application/octet-stream"], ["big.pdf", "application/octet-stream"]]);
  const top = page.el(".ctop").innerHTML;
  assert.match(top, /<span class="fname">shot é\.png<\/span><span class="fsize">2 KB<\/span><button type="button" class="x" data-unfile="7" aria-label="Remove shot é\.png">×<\/button>/);
  assert.match(top, /<li class="refused"><span class="fname">big\.pdf<\/span><span class="fwhy">not attached: over the 10 MB a file may be<\/span><button type="button" class="x" data-unup="\d+" aria-label="Remove big\.pdf">/);
  assert.match(page.el("#toast").textContent, /big\.pdf not attached: over the 10 MB a file may be/);
  assert.deepEqual(JSON.parse(store.get("yard.files.10")), [{ id: 7, name: "shot é.png", kind: "png", size: 2048 }], "only the uploaded file is kept");
  // The refused one goes with its remove control; the kept one stays.
  await page.click({ dataset: { unup: /data-unup="(\d+)"/.exec(top)[1] } });
  assert.doesNotMatch(page.el(".ctop").innerHTML, /big\.pdf/);
  // Text emptied keeps the files; a reload keeps them and asks yardd once whether it holds each.
  const ta = box(page, 10, ""); page.input(ta);
  const again = await liveAt("#needs/topic/10", posts, undefined, { fetch: liveFiles(posts, { upload, uploads }), store });
  await until("the probe of the kept file", () => uploads.some(u => u.head));
  assert.match(again.el("#thread").innerHTML + again.el(".ctop").innerHTML, /shot é\.png/);
  assert.deepEqual(uploads.filter(u => u.head), [{ head: "api/files/7", redirect: "manual" }]);
  // Files alone send a reply (D-319-1, 1), and what was sent leaves the draft.
  box(again, 10, "");
  await again.click({ dataset: { send: "10" }, disabled: false });
  assert.deepEqual(posts, [["api/topics/10/reply", { text: "", reply_to: null, tags: [], cc: [], files: [7] }, false]]);
  assert.equal(store.has("yard.files.10"), false);
});

test("a new thread needs text with its files; a reply with neither is not sent", async () => {
  const posts = [], store = new Map([["yard.files.new", JSON.stringify([{ id: 8, name: "a.png", kind: "png", size: 1 }])]]);
  const page = await liveAt("#needs/new/thread", posts, undefined, { fetch: liveFiles(posts), store });
  box(page, "new", "");
  await page.click({ dataset: { send: "new" }, disabled: false });
  assert.equal(page.el("#toast").textContent, "Write something first");
  box(page, "new", "Look at this");
  await page.click({ dataset: { send: "new" }, disabled: false });
  assert.deepEqual(posts.map(p => [p[0], p[1].text, p[1].files]), [["api/topics", "Look at this", [8]]]);
  const reply = await liveAt("#needs/topic/10", posts, undefined, { fetch: liveFiles(posts) });
  box(reply, 10, " ");
  await reply.click({ dataset: { send: "10" }, disabled: false });
  assert.equal(reply.el("#toast").textContent, "Write something first");
  assert.equal(posts.length, 1);
});

test("a draft's file yardd no longer holds shows as gone with its remove control, and Send carries the rest", async () => {
  const posts = [], store = new Map([["yard.files.10", JSON.stringify([{ id: 5, name: "old.png", kind: "png", size: 1 }, { id: 6, name: "new.png", kind: "png", size: 1 }])]]);
  const page = await liveAt("#needs/topic/10", posts, undefined, { fetch: liveFiles(posts, { held: id => id !== 5 }), store });
  await until("the probe to find file 5 gone", () => page.run("goneFiles.has(5)"));
  page.run("syncComposer()");
  const top = page.el(".ctop").innerHTML;
  assert.match(top, /<li class="gone"><span class="fname">old\.png<\/span><span class="fwhy">is gone: [^<]+<\/span><button type="button" class="x" data-unfile="5" aria-label="Remove old\.png">/);
  assert.match(top, /<li><span class="fname">new\.png<\/span>/);
  box(page, 10, "");
  await page.click({ dataset: { send: "10" }, disabled: false });
  assert.deepEqual(posts.map(p => p[1].files), [[6]]);
  assert.deepEqual(JSON.parse(store.get("yard.files.10")).map(f => f.id), [5], "the gone one stays until removed");
  await page.click({ dataset: { unfile: "5" } });
  assert.equal(store.has("yard.files.10"), false);
});

test("an eleventh file is refused in the page with the reason, and Send waits for an upload under way", async () => {
  const posts = [], uploads = [];
  const ten = Array.from({ length: 10 }, (_, i) => ({ id: 100 + i, name: `f${i}.png`, kind: "png", size: 1 }));
  const page = await liveAt("#needs/topic/10", posts, undefined, { fetch: liveFiles(posts, { uploads, upload: () => [200, { id: 1, name: "x", kind: "png", size: 1 }] }), store: new Map([["yard.files.10", JSON.stringify(ten)]]) });
  page.change(chosen("eleven.png"));
  await until("the eleventh refused", () => page.run(`upFiles["10"].some(u => u.why)`));
  assert.match(page.el(".ctop").innerHTML, /<span class="fname">eleven\.png<\/span><span class="fwhy">not attached: a post takes at most 10 files<\/span>/);
  assert.equal(uploads.filter(u => u.name).length, 0, "nothing was uploaded");
  // An upload still out: Send says to wait and sends nothing.
  page.run(`upFiles["10"] = [{ key: "z", name: "slow.png", size: 1 }]`);
  box(page, 10, "hi");
  await page.click({ dataset: { send: "10" }, disabled: false });
  assert.equal(page.el("#toast").textContent, "Wait for the files to finish uploading");
  assert.equal(posts.length, 0);
});

test("a pasted image is attached; a paste that carries text is left to the box", async () => {
  const posts = [], uploads = [];
  const page = await liveAt("#needs/topic/10", posts, undefined, { fetch: liveFiles(posts, { uploads, upload: n => [200, { id: 9, name: n, kind: "png", size: 2048 }] }) });
  const ta = box(page, 10, "");
  const image = { name: "image.png", size: 2048 };
  const withText = page.fire("paste", { target: ta, clipboardData: { files: [image], getData: t => t === "text/plain" ? "a cell" : "" } });
  assert.equal(withText.prevented, false);
  const pasted = page.fire("paste", { target: ta, clipboardData: { files: [image], getData: () => "" } });
  assert.equal(pasted.prevented, true);
  await until("the pasted image uploaded", () => uploads.length === 1 && idle(page, "10")());
  assert.deepEqual(uploads.map(u => [u.name, u.body]), [["image.png", image]]);
  assert.match(page.el(".ctop").innerHTML, /aria-label="Remove image\.png"/);
});

/* A reply whose request left and got no answer; yardd may have taken it. Reading thread 10 back shows the owner's post
   when `took` holds {text, files}; `down` makes that read fail. */
function lostReply(posts, world, uploads = []) {
  const rest = liveFiles(posts, { uploads, upload: n => [200, { id: 7, name: n, kind: "png", size: 2048 }] });
  return async (url, opt = {}) => {
    const u = String(url).replace("https://yard.example/", "");
    if (opt.method === "POST" && u === "api/topics/10/reply") { posts.push([u, JSON.parse(opt.body), false]); world.sent = true; throw new TypeError("connection lost"); }
    if (world.sent && u === "api/topics/10") {
      if (world.down) return { ok: false, status: 502, text: async () => "" };
      const t = JSON.parse(await (await rest(url, opt)).text());
      if (world.took) t.posts.push({ id: 9999, at: Date.now() + 1000, sender: "owner", kind: "reply", text: world.took.text, tags: [], cc: [], reply_to: null,
        files: world.took.files.map(id => ({ id, name: "shot.png", kind: "png", size: 2048, width: 10, height: 10, removed: false, missing: false })) });
      return { ok: true, status: 200, text: async () => JSON.stringify(t) };
    }
    return rest(url, opt);
  };
}
const kept7 = new Map([["yard.files.10", JSON.stringify([{ id: 7, name: "shot.png", kind: "png", size: 2048 }])]]);

test("a reply with files that got no answer is read back: a post with its text and file ids counts as sent", async () => {
  const posts = [], world = { took: { text: "see", files: [7] } }, store = new Map(kept7);
  const page = await liveAt("#needs/topic/10", posts, undefined, { fetch: lostReply(posts, world), store });
  box(page, 10, "see");
  await page.click({ dataset: { send: "10" }, disabled: false });
  await until("the read-back", () => !page.run(`!!unsure["10"]`));
  assert.equal(posts.length, 1, "nothing is sent again");
  assert.equal(store.has("yard.files.10"), false, "the files it carried leave the draft");
  assert.doesNotMatch(page.el(".cfoot").innerHTML, /may not have sent/);
});

test("a read-back that finds no matching post says it may not have sent, keeps the draft and its files, and offers Send again", async () => {
  const posts = [], store = new Map(kept7);
  // A post with the same text but another set of files is not this send.
  const world = { took: { text: "see", files: [8] } };
  const page = await liveAt("#needs/topic/10", posts, undefined, { fetch: lostReply(posts, world), store });
  box(page, 10, "see");
  await page.click({ dataset: { send: "10" }, disabled: false });
  await until("the read-back", () => page.run(`unsure["10"] && unsure["10"].maybe`));
  assert.match(page.el(".cfoot").innerHTML, /This may not have sent\./);
  assert.equal(page.el("[data-send]").disabled, false, "Send is offered again");
  assert.deepEqual(JSON.parse(store.get("yard.files.10")).map(f => f.id), [7], "the draft keeps its file");
  await page.click({ dataset: { send: "10" }, disabled: false });
  assert.deepEqual(posts.map(p => p[1].files), [[7], [7]], "the owner's press sends it again with the same files");
});

test("a read-back that cannot read keeps Send off and reads again on the next refresh", async () => {
  const posts = [], world = { down: true, took: { text: "see", files: [7] } }, store = new Map(kept7);
  const page = await liveAt("#needs/topic/10", posts, undefined, { fetch: lostReply(posts, world), store });
  box(page, 10, "see");
  await page.click({ dataset: { send: "10" }, disabled: false });
  await until("the failed read", () => page.run(`unsure["10"] && unsure["10"].failed`));
  assert.match(page.el(".cfoot").innerHTML, /This may not have sent\./);
  assert.equal(page.el("[data-send]").disabled, true, "Send stays off");
  await page.click({ dataset: { send: "10" }, disabled: false });
  assert.equal(posts.length, 1, "a press sends nothing");
  world.down = false;
  await page.run("refresh()");
  await until("the second read", () => !page.run(`!!unsure["10"]`));
  assert.equal(posts.length, 1);
  assert.equal(store.has("yard.files.10"), false, "found, so sent");
});

test("files picked together are all listed at once, so Send waits for each; one removed in flight does not let Send go ahead of the rest", async () => {
  const posts = [], uploads = [], store = new Map();
  let release; const hold = { "a.png": new Promise(r => { release = r; }) };
  const ids = { "a.png": 1, "b.png": 2, "c.png": 3 };
  const upload = n => [200, { id: ids[n], name: n, kind: "png", size: 1 }];
  const page = await liveAt("#needs/topic/10", posts, undefined, { fetch: liveFiles(posts, { upload, uploads, hold }), store });
  page.change(chosen("a.png", "b.png", "c.png"));
  await until("the first upload under way", () => uploads.length === 1);
  assert.equal(page.run(`upFiles["10"].length`), 3, "all three are listed as uploading");
  // Remove the one in flight, then press Send: the other two have not uploaded, so Send waits.
  await page.click({ dataset: { unup: page.run(`upFiles["10"][0].key`) } });
  box(page, 10, "hi");
  await page.click({ dataset: { send: "10" }, disabled: false });
  assert.equal(page.el("#toast").textContent, "Wait for the files to finish uploading");
  assert.equal(posts.length, 0);
  release();
  await until("the other two uploaded", () => uploads.length === 3 && idle(page, "10")());
  assert.deepEqual(JSON.parse(store.get("yard.files.10")).map(f => f.id), [2, 3], "the one removed in flight is not kept");
  await page.click({ dataset: { send: "10" }, disabled: false });
  assert.deepEqual(posts.map(p => p[1].files), [[2, 3]]);
  // A file removed before its turn is not uploaded.
  const second = [];
  const page2 = await liveAt("#needs/topic/10", posts, undefined, { fetch: liveFiles(posts, { upload, uploads: second, hold: { "a.png": new Promise(() => {}) } }) });
  page2.change(chosen("a.png", "b.png"));
  await until("a.png out", () => second.length === 1);
  await page2.click({ dataset: { unup: page2.run(`upFiles["10"][1].key`) } });
  assert.equal(page2.run(`upFiles["10"].length`), 1);
  assert.equal(second.length, 1, "b.png was removed before its turn and is not uploaded");
});

test("a post draws its images in bounds from width and height, lazily, opening full size; any other file a row to the viewer; a removed or missing file says so", async () => {
  const page = await at("#needs/topic/10");
  const html = postOf(page.el("#thread").innerHTML, 12);
  const imgs = [...html.matchAll(/<a class="img" href="([^"]+)" target="_blank" rel="noopener" style="--w:(\d+);--h:(\d+)"[^>]*><img src="([^"]+)" width="(\d+)" height="(\d+)" alt="([^"]+)" loading="lazy"/g)];
  assert.deepEqual(imgs.map(m => [m[1], m[2], m[3], m[4], m[5], m[6], m[7]]), [
    ["fixtures/files/1", "1200", "640", "fixtures/files/1", "1200", "640", "queue-depth.png"],
    ["fixtures/files/3", "600", "800", "fixtures/files/3", "600", "800", "front-door.png"]]);
  assert.match(html, /<div class="imgs">/, "images sit in one row that wraps");
  assert.match(html, /<a class="file" href="files\/4" target="_blank" rel="noopener"><span class="kind" aria-hidden="true">PDF<\/span><span class="fname">rollout-plan\.pdf<\/span><span class="fsize">178 KB<\/span><\/a>/);
  assert.match(postOf(page.el("#thread").innerHTML, 13), /<a class="file" href="files\/2" target="_blank" rel="noopener"><span class="kind" aria-hidden="true">HTML<\/span><span class="fname">timeline\.html<\/span>/);
  assert.equal(page.run("fileUrl(3)"), "fixtures/files/3");
  page.run(`(() => { const p = data["topics/10"].posts.find(p => p.id === 12); p.files[0].removed = true; p.files[2].missing = true; renderOpen(false); })()`);
  const after = postOf(page.el("#posts").innerHTML, 12);
  assert.match(after, /<p class="file gone">queue-depth\.png was removed<\/p>/);
  assert.match(after, /<p class="file gone">rollout-plan\.pdf is missing<\/p>/);
  assert.doesNotMatch(after, /fixtures\/files\/1|href="files\/4"/, "neither is drawn or linked");
  const liveDoc = boot({ fixtures: false, fetch: down });
  assert.equal(liveDoc.run("fileUrl(3)"), "api/files/3");
});

test("the viewer's sign-in signs in with the passkey and reloads; a refusal says why and lets it try again", async () => {
  const viewerSrc = fs.readFileSync(path.join(__dirname, "viewer.js"), "utf8");
  const run = async (answer) => {
    const els = {}, el = sel => els[sel] || (els[sel] = { textContent: "", disabled: false, addEventListener(n, f) { this[n] = f; } });
    const calls = [], loc = { reloaded: 0, reload() { this.reloaded++; } };
    const ctx = vm.createContext({
      document: { querySelector: el }, JSON, Promise, Error, location: loc,
      window: { PublicKeyCredential: {} }, PublicKeyCredential: { parseRequestOptionsFromJSON: o => o },
      navigator: { credentials: { get: async o => ({ toJSON: () => ({ id: "cred", for: o.publicKey.challenge }) }) } },
      fetch: async (p, opt) => { calls.push([p, JSON.parse(opt.body)]); return answer(p); }
    });
    vm.runInContext(viewerSrc, ctx);
    await el("#signin").click();
    return { calls, loc, el };
  };
  const ok = j => ({ ok: true, status: 200, json: async () => j });
  const good = await run(p => ok(p === "/auth/login/options" ? { publicKey: { challenge: "v" } } : { ok: true }));
  assert.deepEqual(good.calls, [["/auth/login/options", {}], ["/auth/login", { credential: { id: "cred", for: "v" } }]]);
  assert.equal(good.loc.reloaded, 1);
  const bad = await run(p => p === "/auth/login/options" ? ok({ publicKey: { challenge: "v" } }) : { ok: false, status: 401, json: async () => ({ ok: false, error: "sign_in", detail: "that passkey is not this Yard's" }) });
  assert.equal(bad.loc.reloaded, 0);
  assert.equal(bad.el("#status").textContent, "Not signed in: that passkey is not this Yard's");
  assert.equal(bad.el("#signin").disabled, false);
});

test("an answer keyed with a hyphen matches; \"<key>, <label>\" keeps the label as the note; a reference to a hidden answer reaches its card", async () => {
  const page = boot({ fixtures: true, fetch: down });
  await tick();
  const opts = { recommendation: "", options: [{ key: "ship-now", label: "Ship", recommended: true, body: ["P."] }, { key: "A", label: "Keep", recommended: false, body: ["Q."] }] };
  const ans = text => ({ id: 8, at: 2, sender: "owner", kind: "answer", text, headline: null, tags: [], cc: [], reply_to: 7, answered: null, question: null, to: null });
  const dash = card(page, qpost(opts, { answered: 8 }), [ans("ship-now. Ship")]);
  assert.match(dash, /<span class="qchip">ship-now\. Ship<\/span>/);
  assert.doesNotMatch(dash, /qnote/);
  const keep = card(page, qpost(opts, { answered: 8 }), [ans("A, Keep")]);
  assert.match(keep, /<span class="qchip">A\. Keep<\/span>[^]*<div class="qnote md"><p>Keep<\/p>/, "after a comma the words are the writer's");
  assert.doesNotMatch(card(page, qpost(opts, { answered: 8 }), [ans("A. Keep")]), /qnote/, "the console's own form carries the label");
  assert.match(keep, /data-answer="8"/, "the card stands for the hidden answer's post");
});

test("a reference to an answer whose post is folded away scrolls to its question card", async () => {
  const page = boot({ fixtures: true, fetch: down });
  await tick();
  let went = null;
  const asked = "[data-answer=\"35\"]", real = page.document.querySelector;
  page.document.querySelector = s => s === "#post-35" ? null : s === asked ? { scrollIntoView: o => { went = o; } } : real(s);
  await page.click({ dataset: { post: "35" }, getAttribute: () => "#post-35" });
  assert.deepEqual(JSON.parse(JSON.stringify(went)), { block: "center" });
});

/* ---------- Console 38: Done in place of Archive ---------- */
test("a done thread's open question draws no answer buttons", async () => {
  const open = await liveAt("#needs/topic/10", []);
  assert.match(open.el("#thread").innerHTML, /data-pick=/, "the open thread asks");
  const base = live([]);
  const fetch = async (url, opt) => {
    const r = await base(url, opt);
    if (!/api\/topics\/10$/.test(String(url))) return r;
    const t = JSON.parse(await r.text()); t.state = "closed";
    return { ok: true, status: 200, text: async () => JSON.stringify(t) };
  };
  const page = boot({ fixtures: false, fetch, hash: "#needs/topic/10", wide: true });
  await settle();
  const html = page.el("#thread").innerHTML;
  assert.doesNotMatch(html, /data-pick=/);
  assert.doesNotMatch(html.match(/<header class="one">[\s\S]*?<\/header>/)[0], /Done/, "no Done in the header (Console 63 draws a done thread)");
});

test("an answer picked before the thread closes is not sent: the owner's reply to the done thread is a reply", async () => {
  const posts = [];
  let closed = false;
  const base = live(posts);
  const fetch = async (url, opt) => {
    const r = await base(url, opt);
    if (!closed || (opt && opt.method === "POST") || !/api\/topics\/10$/.test(String(url))) return r;
    const t = JSON.parse(await r.text()); t.state = "closed";
    return { ok: true, status: 200, text: async () => JSON.stringify(t) };
  };
  const page = boot({ fixtures: false, fetch, hash: "#needs/topic/10", wide: true });
  await settle();
  await page.click({ dataset: { pick: "A", q: "18" } });
  assert.match(page.el("#posts").innerHTML, /data-pick="A" data-q="18" aria-pressed="true"/);
  closed = true;
  await page.run("refresh()"); await settle();
  assert.doesNotMatch(page.el("#thread").innerHTML, /data-pick=/);
  typeIn(page, boxNow(page, 10), "One more thing");
  await page.click({ dataset: { send: "10" }, disabled: false });
  assert.equal(posts[0][0], "api/topics/10/reply", "not api/questions/18/answer");
});

test("no Archive or Unarchive wording is left in the page, and no Archived list", async () => {
  const src = ["app.js", "index.html"].map(f => fs.readFileSync(path.join(__dirname, f), "utf8")).join("\n");
  assert.doesNotMatch(src.replace(/archbar/g, ""), /archiv/i);
  const text = html => html.replace(/<[^>]+>/g, " ");
  for (const [boot, hash] of [[liveAt, "#needs"], [liveAt, "#all"], [liveAt, "#w/identities"], [liveAt, "#w/identities/topic/80"],
    [phoneAt, "#needs"], [phoneAt, "#all"], [phoneAt, "#w/identities/topic/80"]]) {
    const page = await boot(hash, []);
    for (const sel of ["#list", "#thread", ".ctop"]) assert.doesNotMatch(text(page.el(sel).innerHTML || ""), /archiv/i, `${hash} ${sel}`);
    if (/topic\/80$/.test(hash)) { await page.click({ dataset: { more: "80" } }); assert.doesNotMatch(text(page.el("#sheet-body").innerHTML), /archiv/i); }
  }
});

/* Sessions (Amendment 26). */
test("a run's address carries its event, and the ticket page lists its runs", async () => {
  const page = await at("#needs/t/t-49");
  assert.deepEqual(JSON.parse(page.run(`JSON.stringify(parseRoute("search/s/12/event/2"))`)), { view: "search", open: { kind: "s", id: "12", event: 2 } });
  assert.equal(page.run(`routeOf("search", { kind: "s", id: "12", event: 2 })`), "search/s/12/event/2");
  const card = page.el("#thread").innerHTML;
  assert.match(card, /data-part="sessions"/);
  assert.match(card, /data-open="s" data-id="14"[^>]*><span class="title">Review · codex\/gpt-6-luna/);
  assert.match(card, /running · 3 events/);
  assert.match(page.run(`runsCard({ status: 401, error: "sign_in" })`), /Sessions are read signed in\.<\/p><button type="button" class="btn" data-sess-signin>Sign in/);
  assert.match(page.run(`runsCard({ status: 200, data: { runs: [] } })`), /No sessions yet\./);
});

test("each event is drawn as plain text, escaped", async () => {
  const page = await at("#needs/s/12");
  const html = page.el("#thread").innerHTML;
  for (const k of ["told", "said", "tool", "compacted", "usage", "end"]) assert.match(html, new RegExp(`class="ev ${k}"`), k);
  const ev = e => page.run(`eventHtml(${JSON.stringify(e)})`);
  const said = ev({ run: 1, n: 5, at: "2026-12-10T10:00:00Z", kind: "said", text: "<b>hi</b> **x**", meta: null });
  assert.match(said, /id="ev-5"/);
  assert.match(said, /&lt;b&gt;hi&lt;\/b&gt; \*\*x\*\*/);
  assert.doesNotMatch(said, /<b>hi/);
  const tool = ev({ run: 1, n: 6, at: "2026-12-10T10:00:00Z", kind: "tool", text: "ls <x>", meta: { name: "Bash", result: "a\nb", failed: true, left_out: 2048 } });
  assert.match(tool, /<b>Bash<\/b> <span class="tag">failed/);
  assert.match(tool, /2048 bytes left out/);
  assert.match(tool, /class="evt code">ls &lt;x&gt;/);
});

test("a running run asks only for events after the last one, appends them, and stops asking once it ended", async () => {
  const asked = [];
  let run = { id: 14, ended_at: null }, events = [{ run: 14, n: 0, at: "2026-12-10T10:00:00Z", kind: "told", text: "go", meta: null }];
  const fetch = async url => {
    if (/^api\/sessions\/14\/events/.test(url)) { asked.push(url); return { ok: true, status: 200, text: async () => JSON.stringify({ run, events }) }; }
    return fixtureFetch({})(url);
  };
  const page = boot({ fixtures: false, fetch, hash: "#needs", wide: true });
  await settle();
  assert.equal(await page.run(`syncRun("14")`), true);
  assert.equal(asked.at(-1), "api/sessions/14/events");
  events = [{ run: 14, n: 1, at: "2026-12-10T10:01:00Z", kind: "said", text: "done", meta: null }];
  assert.equal(await page.run(`syncRun("14")`), true);
  assert.equal(asked.at(-1), "api/sessions/14/events?after=0");
  assert.deepEqual(JSON.parse(page.run(`JSON.stringify(runs["14"].events.map(e => e.n))`)), [0, 1]);
  events = []; run = { id: 14, ended_at: "2026-12-10T10:02:00Z" };
  assert.equal(await page.run(`syncRun("14")`), true);
  const n = asked.length;
  assert.equal(await page.run(`syncRun("14")`), false);
  assert.equal(asked.length, n, "an ended run is not asked again");
});

/* A run opened on a stub page: its events request answered by `answer()`, as [status, body]. */
function liveRun(answer) {
  return boot({ fixtures: false, wide: true, hash: "#needs/s/14", fetch: async url => {
    if (!/^api\/sessions\/14\/events/.test(url)) return fixtureFetch({})(url);
    const [status, body] = answer();
    return { ok: status === 200, status, text: async () => JSON.stringify(body) };
  } });
}
const runEvent = n => ({ run: 14, n, at: "2026-12-10T10:00:00Z", kind: "said", text: `event ${n}`, meta: null });

test("a 401 after a running run has loaded offers Sign in above its events, which stay; a good read clears it", async () => {
  let reply = [200, { run: { id: 14, ended_at: null, started_at: 1, kind: "review" }, events: [runEvent(0)] }];
  const page = liveRun(() => reply);
  await settle();
  assert.doesNotMatch(page.el("#thread").innerHTML, /data-sess-signin/);
  assert.match(page.el("#thread").innerHTML, /<div id="run-notice"><\/div>/);
  // From here a poll draws in place: the run's elements stand, as in a browser.
  const list = page.el("#run-events");
  list.dataset.run = "14"; list.insertAdjacentHTML = (where, html) => { list.innerHTML += html; };
  page.el("#thread").innerHTML = "SENTINEL";
  reply = [401, { error: "sign_in" }];
  await page.run(`refresh()`); await settle();
  assert.equal(page.el("#thread").innerHTML, "SENTINEL", "the events are not drawn again");
  assert.match(page.el("#run-notice").innerHTML, /Sessions are read signed in\.<\/p><button type="button" class="btn" data-sess-signin>Sign in/);
  assert.equal(page.run(`runs["14"].events.length`), 1, "the events read before stay");
  reply = [200, { run: { id: 14, ended_at: null, started_at: 1, kind: "review" }, events: [runEvent(0), runEvent(1)] }];
  await page.run(`refresh()`); await settle();
  assert.equal(page.el("#run-notice").innerHTML, "");
  // A full draw, such as one on opening the page again, shows the notice too.
  reply = [401, { error: "sign_in" }];
  await page.run(`refresh()`); await settle();
  page.run(`renderRun(true)`);
  assert.match(page.el("#thread").innerHTML, /<div id="run-notice">[^]*data-sess-signin[^]*<\/div><div class="events" id="run-events"[^]*event 1/);
});

test("the first event of a run that had none is appended in place, not by drawing the page again", async () => {
  let events = [];
  const page = liveRun(() => [200, { run: { id: 14, ended_at: null, started_at: 1, kind: "review" }, events }]);
  await settle();
  assert.match(page.el("#run-events").innerHTML || page.el("#thread").innerHTML, /No events yet\./);
  const list = page.el("#run-events");
  list.dataset.run = "14"; list.innerHTML = '<p class="empty">No events yet.</p>';
  list.insertAdjacentHTML = (where, html) => { list.innerHTML += html; };
  page.el("#thread").innerHTML = "SENTINEL";
  events = [runEvent(0)];
  await page.run(`refresh()`); await settle();
  assert.equal(page.el("#thread").innerHTML, "SENTINEL", "no full draw");
  assert.doesNotMatch(list.innerHTML, /No events yet/);
  assert.match(list.innerHTML, /id="ev-0"/);
});

test("search: a hit names its ticket and title, bolds the found word, opens the run at its event, and an older answer is dropped", async () => {
  const page = await at("#search");
  assert.match(page.el("#list").innerHTML, /id="sq"/);
  assert.match(page.el("#list").innerHTML, /aria-pressed="true" disabled>Sessions</);
  assert.doesNotMatch(page.el("#list").innerHTML, /Place|Sender/);
  const row = page.run(`hitRow({ run: 12, n: 2, kind: "tool", ticket: "t-49", title: "Fix <it>", role: "fiber", at: "2026-12-10T10:00:00Z", snippet: "ran [cargo] test [x]" }, "cargo")`);
  assert.match(row, /data-open="s" data-id="12" data-event="2"/);
  assert.match(row, /t-49 Fix &lt;it&gt;/);
  assert.match(row, /ran <b>cargo<\/b> test \[x\]/);
  assert.match(page.run(`hitRow({ run: 9, n: 40, kind: "said", ticket: null, title: null, role: "surveyor", at: "2026-12-10T10:00:00Z", snippet: "s" }, "s")`), /Surveyor|surveyor/);
  assert.equal(page.run(`keyAction({ key: "k", metaKey: true }, { typing: false, composer: false, sheet: false, g: false, touch: false })`), "search");
  assert.equal(page.run(`keyAction({ key: "k", ctrlKey: true }, { typing: true, composer: true, sheet: false, g: false, touch: false })`), "search");
});

/* Answers the test holds: the request for a query is answered when the test calls its release. */
function heldSearch() {
  const release = {};
  const fetch = url => {
    const m = /^api\/sessions\/search\?q=(.+)$/.exec(String(url));
    if (!m) return fixtureFetch({})(url);
    const q = decodeURIComponent(m[1]);
    return new Promise(res => { release[q] = () => res({ ok: true, status: 200, text: async () => JSON.stringify({ hits: [{ run: 12, n: 2, kind: "said", ticket: "t-49", title: "T", role: null, at: 1765380030000, snippet: `a [${q}] word` }] }) }); });
  };
  return { fetch, release };
}

test("search: the answer to the newer query stays when the older one answers last", async () => {
  const { fetch, release } = heldSearch();
  const page = boot({ fixtures: false, fetch, hash: "#search", wide: true });
  await settle();
  page.run(`search.q = "old"; globalThis.p1 = runSearch(); search.q = "new"; globalThis.p2 = runSearch();`);
  release.new(); await page.run(`p2`);
  assert.equal(page.run(`search.answer.q`), "new");
  release.old(); await page.run(`p1`);
  assert.equal(page.run(`search.answer.q`), "new", "the older answer, arriving last, is not drawn");
  assert.match(page.el("#list #sres").innerHTML, /<b>new<\/b>/);
});

test("search: a key invalidates the answer in flight, before the 200 ms wait ends, and under two bytes too", async () => {
  const { fetch, release } = heldSearch();
  const page = boot({ fixtures: false, fetch, hash: "#search", wide: true });
  await settle();
  page.run(`search.q = "old"; globalThis.p1 = runSearch();`);
  page.run(`searchInput("")`);   // the box is cleared; its request has not started
  release.old(); await page.run(`p1`);
  assert.equal(page.run(`search.answer`), null, "the old hits are not drawn for an empty box");
  assert.equal(page.el("#list #sres").innerHTML, "");
  page.run(`clearTimeout(search.timer); search.q = "older"; globalThis.p2 = runSearch();`);
  page.run(`searchInput("newer")`);   // typed; its request starts in 200 ms
  release.older(); await page.run(`p2`);
  assert.equal(page.run(`search.answer`), null, "the old hits are not drawn, or opened, for the new query");
  page.run(`clearTimeout(search.timer)`);
});

/* ---------- the permission card (console-api.md, Amendment 2026-12-05 (8), ticket 35) ---------- */
const PERM_NOW = 1796216000000 + 5 * 60000;   // five minutes after topic 100's request
const permCard = page => (/<section class="perm[\s\S]*?<\/section>/.exec(page.el("#thread").innerHTML) || [""])[0];

test("the permission card shows the role, its reason, tool, input, wait and the asked-before line; Show all reads the whole input", async () => {
  const posts = [], asked = [];
  const fetch = live(posts);
  const page = boot({ fixtures: false, hash: "#needs/topic/100", wide: true, now: PERM_NOW, fetch: async (url, opt) => { asked.push(String(url)); return fetch(url, opt); } });
  await settle();
  const card = permCard(page);
  assert.match(card, /^<section class="perm owed" aria-label="Flywheel wants to run a command">/);
  assert.match(card, /<p class="head">Flywheel wants to run a command<\/p>/);
  assert.match(card, /<p class="psays">Flywheel says<\/p><p class="preason">The release needs the tag pushed; \*this\* is \*\*not\*\* Markdown\.<\/p>/, "the reason is plain text");
  assert.match(card, /<p class="ptool">Bash<\/p><pre class="pinput"><code>rm -rf build/);
  assert.match(card, /<p class="pstate">Waiting 5 min<\/p>/);
  assert.match(card, /Asked 3 times this week\. A standing rule is yours to add in the harness's settings/);
  assert.doesNotMatch(card, /data-[a-z-]*rule/, "no control for a standing rule");
  assert.doesNotMatch(page.el("#posts").innerHTML, /flywheel says: /, "the post's text is the card, not drawn twice");
  // Cut at 2,000 bytes, with Show all.
  const shown = /<code>([\s\S]*?)<\/code>/.exec(card)[1];
  assert.ok(!shown.includes("git push origin v1.2"), "the cut input stops before its end");
  assert.match(card, /<button type="button" class="qshow" data-perm-all="21">Show all<\/button>/);
  await page.click({ dataset: { permAll: "21" } });
  assert.ok(asked.some(u => /api\/permissions\/21$/.test(u)), "the whole input is read from GET /api/permissions/21");
  const whole = (/<section class="perm[\s\S]*?<\/section>/.exec(page.el("#posts").innerHTML) || [""])[0];   // the poll's redraw writes the posts
  assert.match(whole, /git push origin v1\.2/);
  assert.doesNotMatch(whole, /Show all/);
});

test("a permission card's Show all is a 44px target on a phone", () => {
  const css = fs.readFileSync(path.join(__dirname, "app.css"), "utf8");
  assert.match(css, /^  [^\n]*\.perm \.qshow \{ min-height: 44px; \}/m, "Show all is in the phone's indented 44px rule");
});

test("the permission card draws Markdown and HTML in its input literally, and says how many values were hidden", async () => {
  const page = await liveAt("#needs/topic/100", [], undefined, { now: PERM_NOW });
  const card = permCard(page);
  assert.match(card, /echo \*\*rm\*\* \[docs\]\(https:\/\/evil\.example\) &lt;button&gt;Allow&lt;\/button&gt;/);
  assert.doesNotMatch(card, /<strong>|<em>|<a |<button>Allow/, "nothing in the input is bold, a link or a control");
  assert.match(card, /<p class="pline">2 values hidden: Allow runs the full command<\/p>/);
  page.run(`data["topics/100"].posts[0].permission.hidden = 1; renderOpen(true)`);
  assert.match(permCard(page), /1 value hidden: Allow runs the full command/);
  page.run(`data["topics/100"].posts[0].permission.hidden = 0; data["topics/100"].posts[0].permission.asked_before = 0; renderOpen(true)`);
  assert.doesNotMatch(permCard(page), /hidden|Asked \d+ times/, "no hidden line with none removed, no asked-before line with none before");
});

test("Allow once and Deny, with and without a note, send the permission write", async () => {
  const posts = [];
  const page = await liveAt("#needs/topic/100", posts, undefined, { now: PERM_NOW });
  const card = permCard(page);
  assert.match(card, /<button type="button" class="pick" data-perm-allow="21">Allow once<\/button><button type="button" class="pick" data-perm-deny="21">Deny<\/button>/);
  await page.click({ dataset: { permAllow: "21" }, disabled: false });
  await page.click({ dataset: { permDeny: "21" }, disabled: false });
  assert.equal(page.el("#sheet").open, true, "Deny opens its note");
  assert.match(page.el("#sheet-body").innerHTML, /<textarea id="deny-note" rows="1"><\/textarea>/);
  assert.doesNotMatch(page.el("#sheet-body").innerHTML, /passkey/i, "a session write asks for no passkey");
  page.el("#deny-note").value = "  ";
  await page.click({ dataset: { sheet: "ok" }, disabled: false });
  await page.click({ dataset: { permDeny: "21" }, disabled: false });
  page.el("#deny-note").value = "Not on main.";
  await page.click({ dataset: { sheet: "ok" }, disabled: false });
  assert.deepEqual(posts, [
    ["api/permissions/21", { answer: "allow" }, false],
    ["api/permissions/21", { answer: "deny" }, false],
    ["api/permissions/21", { answer: "deny", note: "Not on main." }, false]
  ]);
});

test("an answered permission card reads Allowed or Denied with its note, an expired one Not answered, each without buttons", async () => {
  const page = await liveAt("#needs/topic/102", [], undefined, { now: PERM_NOW });
  const denied = permCard(page), at = t => page.run(`when(${t})`);
  assert.match(denied, /^<section class="perm done denied" aria-label="Flywheel wants to run a command, Denied [^"]+">/);
  assert.ok(denied.includes(`<p class="pstate">Denied ${at(1796216000000 - 3500000)}</p><p class="pnote">Find out who holds it first.</p>`));
  assert.doesNotMatch(denied, /data-perm-|owed/);
  page.run(`Object.assign(data["topics/102"].posts[0].permission, { state: "allowed", note: null }); renderOpen(true)`);
  assert.match(permCard(page), /<p class="pstate">Allowed [^<]+<\/p>/);
  const expired = permCard(await liveAt("#needs/topic/104", [], undefined, { now: PERM_NOW }));
  assert.ok(expired.includes(`<p class="pstate">Not answered ${at(1796216000000 - 1200000)}</p>`));
  assert.match(expired, /^<section class="perm done expired"/);
  assert.doesNotMatch(expired, /Denied|data-perm-|owed/, "not drawn as a deny");
});

test("a waiting permission's wait keeps moving while the poll finds nothing new", async () => {
  const page = await liveAt("#needs/topic/100", [], undefined, { now: PERM_NOW });
  assert.match(permCard(page), /<p class="pstate">Waiting 5 min<\/p>/);
  page.run(`Date.now = () => ${PERM_NOW + 5 * 60000}`);   // five minutes pass; yardd answers with the same bodies
  await page.run("refresh()"); await settle();
  assert.match(page.el("#posts").innerHTML, /<p class="pstate">Waiting 10 min<\/p>/, "drawn again though no response changed");
});

test("a waiting permission sorts first in Needs you, and an expired one stays there until opened", async () => {
  const page = await liveAt("#needs", [], undefined, { now: PERM_NOW });
  const html = page.el("#list").innerHTML, yours = html.indexOf("Yours, nothing needed");
  const rows = [...html.matchAll(/data-row="(\d+)"/g)].map(m => Number(m[1]));
  assert.equal(rows[0], 100, "the waiting permission is first, though others are newer");
  assert.ok(html.indexOf('data-row="104"') !== -1 && html.indexOf('data-row="104"') < yours, "the expired, unopened permission is listed, and needs you");
  assert.ok(html.indexOf('data-row="102"') > yours, "an answered one does not");
  // Once opened, yardd lists it with owes [] and it leaves Needs you.
  page.run(`data["topics?state=open"].topics.find(t => t.id === 104).owes = []; render()`);
  assert.ok(page.el("#list").innerHTML.indexOf('data-row="104"') > page.el("#list").innerHTML.indexOf("Yours, nothing needed"), "opened, it moves below the heading and is still listed");
  // Fixtures mode lists it with the open threads, as yardd does.
  const all = fixture("threads.json");
  const open = JSON.parse(page.run(`fixtureThreads("topics?state=open", ${JSON.stringify(JSON.stringify(all))})`)).topics.map(t => t.id);
  assert.ok(open.includes(104) && open.includes(100) && !open.includes(102));
});

test("a Tickets row's chips: urgent first, saying who set it and why, or the mark, or the ticket it inherits from", () => {
  const page = boot({ fixtures: true, fetch: down });
  const chips = t => page.run(`ticketChips(${JSON.stringify({ labels: ["hot"], priority: "normal", priority_effective: "normal", priority_by: null, priority_why: null, priority_from: null, fixes_main: false, fixes_main_by: null, fixes_main_why: null, ...t })})`);
  const own = chips({ priority: "urgent", priority_effective: "urgent", priority_by: "surveyor", priority_why: "checks fail", priority_from: null });
  assert.match(own, /^<span class="tag urgent" role="img" title="Urgent, set by surveyor: checks fail" aria-label="Urgent, set by surveyor: checks fail">urgent<\/span> <span class="tag">hot<\/span>$/, "urgent comes first, before the labels");
  const inherited = chips({ priority_effective: "urgent", priority_from: "t-7" });
  assert.match(inherited, /aria-label="Urgent: it blocks t-7, which is urgent"/);
  assert.match(inherited, /title="Urgent: it blocks t-7, which is urgent"/);
  const marked = chips({ priority_effective: "urgent", fixes_main: true, fixes_main_by: "flywheel", fixes_main_why: "main fails" });
  assert.match(marked, /aria-label="Urgent: marked as the fix for main by flywheel: main fails"/);
  const both = chips({ priority: "urgent", priority_effective: "urgent", priority_by: "owner", priority_why: "now", fixes_main: true, fixes_main_by: "flywheel", fixes_main_why: "main fails" });
  assert.match(both, /aria-label="Urgent, set by owner: now"/, "its own level comes before the mark");
  const greenMain = chips({ priority_effective: "urgent", priority_from: "t-7", fixes_main: true, fixes_main_by: "flywheel", fixes_main_why: "main fails" });
  assert.match(greenMain, /aria-label="Urgent: it blocks t-7, which is urgent"/, "a mark that adds nothing (main green) gives way to the ticket it inherits from");
  assert.equal(chips({}), `<span class="tag">hot</span>`, "a normal ticket has no priority chip");
  assert.equal(chips({ priority: "low", priority_effective: "low" }), `<span class="tag">hot</span>`, "no low chip");
  assert.equal(chips({ fixes_main: true, fixes_main_by: "flywheel", fixes_main_why: "x" }), `<span class="tag">hot</span>`, "no fixes-main chip while the mark adds nothing");
});

test("the console has no priority control: no page sends a priority write", () => {
  assert.doesNotMatch(src, /\/priority\b/, "no request names a priority route");
  assert.doesNotMatch(src, /data-action="priority|data-priority/, "no priority button");
});

/* ---------- Console 61: the thread beside its channel, resizable (Amendment 2026-12-07 (20); Amendment 2026-12-09 (23)) ---------- */
const layoutOf = page => page.el("#app").dataset.layout;
/* The thread's bar. A redraw of an open thread replaces the bar alone (outerHTML), a first drawing the whole column: the
   stub page's bar writes its outerHTML into the column, so the column always holds the bar last drawn. */
function headOf(page) {
  const col = page.el("#thread"), bar = page.el("header");
  if (!Object.getOwnPropertyDescriptor(bar, "outerHTML")?.set) {
    Object.defineProperty(bar, "outerHTML", { set: v => { col.innerHTML = col.innerHTML.replace(/<header class="one">[^]*?<\/header>/, () => v); }, get: () => "" });
  }
  return col.innerHTML.match(/<header class="one">[^]*?<\/header>/)[0];
}

test("a thread opens as a second card beside its channel, 560px at first; the channel alone has no second card", async () => {
  const alone = await at("#w/identities");
  assert.equal(layoutOf(alone), "", "no thread: the channel fills the window");
  assert.equal(alone.el("#h-thread").hidden, true, "no thread, no thread handle");
  const page = await at("#w/identities/topic/10");
  assert.equal(layoutOf(page), "two", "the thread beside its channel");
  assert.equal(page.el("#h-thread").hidden, false);
  assert.equal(page.run("threadWidth()"), 560, "560px wide at first");
  assert.match(page.el("#list").innerHTML, /data-open="topic" data-id="10" aria-current="true"/, "the opened entry is marked");
  const css = fs.readFileSync(path.join(__dirname, "app.css"), "utf8");
  assert.match(css, /\.app\[data-layout="two"\] \{ grid-template-columns: var\(--nav-w, 216px\) 8px minmax\(320px, 1fr\) 8px var\(--thread-w, 560px\); \}/, "the channel takes the rest, at least 320px");
  assert.match(css, /\.thread:has\(> #chat-posts\) \{ --col-pad: max\(28px, calc\(\(100% - 860px\) \/ 2\)\); \}/, "a channel's column is at most 860px, centred");
});

test("the thread's handle keeps the thread at least 460px and the channel at least 320px; keys move it and the width is kept", async () => {
  const store = new Map();
  const page = await at("#w/identities/topic/10", { store });
  page.run("window.innerWidth = 1440");
  const h = page.el("#h-thread"), n = page.el("#h-nav");
  h.id = "h-thread"; n.id = "h-nav"; h.classList.toggle("handle", true); n.classList.toggle("handle", true);
  page.document.activeElement = h;
  const max = 1440 - 216 - 16 - 320;
  assert.equal(page.key("ArrowLeft").prevented, true);
  assert.equal(page.run("threadWidth()"), 576, "left widens the thread by 16px");
  page.key("ArrowRight"); page.key("ArrowRight");
  assert.equal(page.run("threadWidth()"), 544);
  page.key("Home");
  assert.equal(page.run("threadWidth()"), 460, "Home: its least width");
  page.key("ArrowRight");
  assert.equal(page.run("threadWidth()"), 460, "never under 460px");
  page.key("End");
  assert.equal(page.run("threadWidth()"), max, "End: as wide as leaves the channel 320px");
  page.key("ArrowLeft");
  assert.equal(page.run("threadWidth()"), max, "never so wide that the channel is under 320px");
  page.run("setWidth('h-thread', 700)");
  assert.equal(store.get("yard.width.thread"), "700", "kept on the device");
  page.document.activeElement = n;
  page.key("ArrowRight");
  assert.equal(page.run("navWidth()"), 232);
  page.key("End"); assert.equal(page.run("navWidth()"), 340);
  page.key("Home"); assert.equal(page.run("navWidth()"), 180);
  assert.equal(store.get("yard.width.nav"), "180");
  assert.equal(page.key("Escape").prevented, false, "other keys are not the handle's");
  const again = await at("#w/identities/topic/10", { store });
  assert.deepEqual([again.run("threadWidth()"), again.run("navWidth()")], [700, 180], "both widths are used again after a reload");
});

test("when the left column, 320px of channel and 460px of thread do not fit, the thread covers the channel", async () => {
  const page = await at("#w/identities/topic/10");
  page.run("window.innerWidth = 1000; syncWidths()");
  assert.equal(layoutOf(page), "cover", "at 1000px the thread covers the channel; the left column stays");
  page.run("window.innerWidth = 1100; syncWidths()");
  assert.equal(layoutOf(page), "two");
});

test("Expand shows the thread by itself and reads Collapse thread, which puts the channel back; ?solo=1 restores it", async () => {
  const page = await at("#w/identities/topic/10");
  let head = headOf(page);
  assert.match(head, /data-more="10"[^>]*>[^]*?<\/button><button type="button" class="ico tx" data-solo aria-label="Expand thread" title="Expand thread">[^]*?<\/button><button type="button" class="ico tx" data-closethread aria-label="Close thread"/, "⋯, then Expand, then Close");
  await page.click({ dataset: { solo: "" } });
  assert.equal(page.ctx.location.hash, "w/identities/topic/10?solo=1", "the address keeps it");
  assert.equal(layoutOf(page), "solo", "the channel's card is hidden");
  assert.equal(page.el("#h-thread").hidden, true);
  head = headOf(page);
  assert.match(head, /data-solo aria-label="Collapse thread"/);
  assert.doesNotMatch(head, /Expand thread/);
  assert.match(fs.readFileSync(path.join(__dirname, "app.css"), "utf8"), /\.app\[data-layout="solo"\] \.thread:has\(> header\.one\) \{ --col-pad: max\(28px, calc\(\(100% - 860px\) \/ 2\)\); \}/, "centred at the channel's reading width");
  await page.click({ dataset: { solo: "" } });
  assert.equal(page.ctx.location.hash, "w/identities/topic/10");
  assert.equal(layoutOf(page), "two", "Collapse thread puts the channel back");
  assert.match(headOf(page), /aria-label="Expand thread"/);
  const reloaded = await at("#w/identities/topic/10?solo=1");
  assert.equal(layoutOf(reloaded), "solo", "a reload restores it");
  assert.match(headOf(reloaded), /aria-label="Collapse thread"/);
  const none = await at("#w/identities?solo=1");
  assert.equal(layoutOf(none), "", "with no thread open there is nothing to show by itself");
});

test("the thread stays by itself until it is closed; closing it and opening another shows the channel again", async () => {
  const page = await at("#w/identities/topic/10?solo=1");
  page.go("w/identities/topic/75"); await settle();   // a link in the thread to another thread
  assert.equal(page.ctx.location.hash, "w/identities/topic/75?solo=1", "still by itself, and the address says so");
  assert.equal(layoutOf(page), "solo");
  await page.click({ dataset: { go: "general" } });   // another place on the left
  page.go(page.ctx.location.hash); await settle();
  assert.equal(page.ctx.location.hash, "general/topic/75?solo=1");
  assert.equal(layoutOf(page), "solo");
  await page.click({ dataset: { closethread: "" } });
  assert.equal(page.ctx.location.hash, "general");
  page.go("general"); await settle();
  assert.equal(layoutOf(page), "");
  page.go("general/topic/70"); await settle();
  assert.equal(layoutOf(page), "two", "another thread opens beside the channel");
  assert.match(headOf(page), /aria-label="Expand thread"/);
  page.go("general/topic/70?solo=1"); await settle();
  page.key("Escape");
  assert.equal(page.ctx.location.hash, "general", "Escape closes the thread");
  page.go("general"); await settle();
  page.go("general/topic/70"); await settle();
  assert.equal(layoutOf(page), "two");
});

test("from 900px the open thread is kept when another place is picked on the left; System keeps it out of sight", async () => {
  const page = await at("#w/identities/topic/10");
  await page.click({ dataset: { go: "general" } });
  assert.equal(page.ctx.location.hash, "general/topic/10", "the place and the open thread are both in the address");
  page.go("general/topic/10"); await settle();
  assert.match(page.el("#thread").innerHTML, /id="post-/, "the thread still shows");
  assert.match(page.el("#nav").innerHTML, /data-go="general" aria-current="true"/);
  await page.click({ dataset: { go: "needs" } });
  assert.equal(page.ctx.location.hash, "inbox/topic/10");
  page.go("inbox/topic/10"); await settle();
  await page.click({ dataset: { go: "system" } });
  assert.equal(page.ctx.location.hash, "system/topic/10", "System draws no thread, and the address keeps it");
  page.go("system/topic/10"); await settle();
  assert.equal(page.run("state.open"), null, "System draws no thread");
  await page.click({ dataset: { go: "w/identities" } });
  assert.equal(page.ctx.location.hash, "w/identities/topic/10", "the thread is back when another place is picked");
  page.go("w/identities/topic/10"); await settle();
  await page.click({ dataset: { go: "general" } });
  assert.equal(page.ctx.location.hash, "general/topic/10");
  // Under 900px nothing changes: picking a place leaves the thread.
  const phone = await at("#w/identities/topic/10", { wide: false });
  await phone.click({ dataset: { go: "general" } });
  assert.equal(phone.ctx.location.hash, "general");
});

test("System keeps a thread that was by itself, and the address says so: a reload of System, then another place, restores it", async () => {
  const page = await at("#w/identities/topic/10?solo=1");
  await page.click({ dataset: { go: "system" } });
  assert.equal(page.ctx.location.hash, "system/topic/10?solo=1", "System's address keeps the thread and its state");
  page.go("system/topic/10?solo=1"); await settle();
  assert.equal(page.run("state.view"), "system");
  assert.equal(page.run("state.open"), null, "System draws no thread");
  assert.match(page.el("#thread").innerHTML, /<h2>System<\/h2>/, "System shows");
  // A reload of that address: System still shows, with the thread kept.
  const reloaded = await at("#system/topic/10?solo=1");
  assert.equal(reloaded.run("state.view"), "system");
  assert.match(reloaded.el("#thread").innerHTML, /<h2>System<\/h2>/, "the address's thread is hidden, not drawn");
  assert.equal(reloaded.el("#app").dataset.view, "pane");
  await reloaded.click({ dataset: { go: "general" } });
  assert.equal(reloaded.ctx.location.hash, "general/topic/10?solo=1", "the thread comes back by itself");
  reloaded.go("general/topic/10?solo=1"); await settle();
  assert.equal(layoutOf(reloaded), "solo");
  // Not by itself: it comes back beside its channel.
  const two = await at("#system/topic/10");
  await two.click({ dataset: { go: "w/identities" } });
  assert.equal(two.ctx.location.hash, "w/identities/topic/10");
});

test("a link from a thread by itself to another thread's post keeps the post in the address", async () => {
  const page = await at("#w/identities/topic/10?solo=1");
  page.go("w/identities/topic/75/post/3"); await settle();
  assert.equal(page.ctx.location.hash, "w/identities/topic/75/post/3?solo=1", "still by itself, and the post is kept");
});

test("#inbox opens Inbox and #needs opens it too; the left column and the list's head say Inbox", async () => {
  for (const h of ["#inbox", "#needs"]) {
    const page = await at(h);
    assert.equal(page.run("state.view"), "inbox");
    assert.match(page.el("#nav").innerHTML, /data-go="inbox" aria-current="true"[^>]*>[^]*?Inbox/);
    assert.match(page.el("#list").innerHTML, /<h2 id="list-title">Inbox<\/h2>/);
    assert.doesNotMatch(page.el("#nav").innerHTML, />Needs you</);
  }
  const t = await at("#inbox/topic/10");
  assert.equal(t.run("state.open.id"), "10");
});

test("the place and the open thread are restored from the address after a reload", async () => {
  const page = await at("#dm/coordinator/topic/90");
  assert.equal(page.run("state.view"), "dm/coordinator");
  assert.equal(page.run("state.open.id"), "90");
  assert.match(page.el("#nav").innerHTML, /data-go="dm\/coordinator" aria-current="true"/);
  assert.match(page.el("#thread").innerHTML, /id="post-/);
  assert.equal(layoutOf(page), "two");
});

test("Needs you lists every thread the owner owes, seven of them, with no limit", async () => {
  const base = fixture("threads.json"), t = base.topics.find(x => x.id === 60);
  const seven = Array.from({ length: 7 }, (_, i) => ({ ...t, id: 6000 + i, title: `Owed thread ${i}`, owes: ["owner"], muted: false, last_at: t.last_at + i }));
  const page = boot({ fixtures: true, wide: true, hash: "#needs", fetch: async url => /fixtures\/threads\.json$/.test(url) ? { ok: true, status: 200, text: async () => JSON.stringify({ ...base, topics: seven }) } : fromFixtures(url) });
  await settle();
  const ids = [...page.el("#list").innerHTML.matchAll(/data-open="topic" data-id="(\d+)"/g)].map(m => Number(m[1]));
  assert.deepEqual(ids.sort(), seven.map(x => x.id), "all seven are listed");
});

/* ---------- notifications in the installed console (ticket 37) ---------- */
const pushRead = (devices = []) => ({ public_key: "AQID", key_fingerprint: "3f9a 0c41 d27e 88b5", key_made_at: "2026-12-11T14:20:05Z", contact: true,
  settings: { permission: true, needs_you: true, alerts: true, replies: false }, devices });
/* A browser that can be sent notifications: `perm` is what the prompt answers. Each call the page makes is in `log`. */
function pushBrowser({ perm = "granted", ua = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_1 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.1 Mobile/15E148 Safari/604.1", badge = true } = {}) {
  const log = [];
  const sub = { toJSON: () => ({ endpoint: "https://web.push.apple.com/QGabc", keys: { p256dh: "pk", auth: "au" } }), unsubscribe: async () => { log.push(["unsubscribe"]); return true; } };
  let held = null;
  const reg = { pushManager: { getSubscription: async () => held, subscribe: async o => { log.push(["subscribe", Array.from(o.applicationServerKey), o.userVisibleOnly]); held = sub; return sub; } } };
  const navigator = {
    userAgent: ua, credentials: { get: async () => ({ toJSON: () => ({ id: "cred" }) }) },
    serviceWorker: { ready: Promise.resolve(reg), register: async u => { log.push(["register", u]); return reg; }, addEventListener: (n, f) => { if (n === "message") navigator.onSw = f; }, startMessages() {} },
    ...(badge ? { setAppBadge: async n => { log.push(["badge", n]); }, clearAppBadge: async () => { log.push(["badge", "clear"]); } } : {}),
  };
  const Notification = { permission: "default", requestPermission: async () => { log.push(["permission"]); Notification.permission = perm; return perm; } };
  return { log, globals: { navigator, Notification, PushManager: function () {}, atob }, navigator };
}
/* yardd for the sheet: GET /api/push answers `state`; each write is in `sent` and changes `state` as yardd would. */
function pushYardd(state) {
  const sent = [];
  const fetch = async (url, opt = {}) => {
    const u = String(url).replace("https://yard.example/", "");
    const ok = j => ({ ok: true, status: 200, text: async () => JSON.stringify(j), json: async () => j });
    if (!opt.method || opt.method === "GET") return u === "api/push" ? ok(state) : u === "api/nav" ? ok(fixture("nav.json")) : down();
    const body = opt.body ? JSON.parse(opt.body) : null;
    sent.push([opt.method, u, body]);
    if (u === "api/push/subscriptions") { state.devices.push({ id: 7, label: body.label, added_at: 1, last_sent_at: null, failing: false }); return ok({ ok: true, id: 7, text: "Notifications are on for this device" }); }
    const m = u.match(/^api\/push\/subscriptions\/(\d+)$/);
    if (m) { state.devices = state.devices.filter(d => String(d.id) !== m[1]); return ok({ ok: true, text: "The device is removed" }); }
    if (u === "api/push/settings") { state.settings = body; return ok({ ok: true, settings: body }); }
    if (u === "api/push/test") return ok({ ok: true, text: "A test is on its way to every device" });
    return down();
  };
  return { sent, fetch };
}

test("notifications: the label is filled in from the browser, and an empty or long one is refused", async () => {
  const page = boot({ fixtures: true, fetch: down });
  const label = ua => page.run(`deviceLabel(${JSON.stringify(ua)})`);
  assert.equal(label("Mozilla/5.0 (iPhone; CPU iPhone OS 18_1 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.1 Mobile/15E148 Safari/604.1"), "iPhone, Safari");
  assert.equal(label("Mozilla/5.0 (iPhone; CPU iPhone OS 18_1 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Mobile/15E148"), "iPhone, Safari", "a Home Screen app drops Safari/");
  assert.equal(label("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36"), "Mac, Chrome");
  assert.equal(label("Mozilla/5.0 (Linux; Android 14) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Mobile Safari/537.36"), "Android, Chrome");
  assert.equal(label("Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:133.0) Gecko/20100101 Firefox/133.0"), "Windows, Firefox");
  assert.equal(label(""), "This device");
  assert.deepEqual(JSON.parse(page.run(`JSON.stringify(labelCheck("  "))`)), { why: "Name this device" });
  assert.deepEqual(JSON.parse(page.run(`JSON.stringify(labelCheck(" Phone "))`)), { label: "Phone" });
  assert.deepEqual(JSON.parse(page.run(`JSON.stringify(labelCheck("é".repeat(40)))`)), { label: "é".repeat(40) }, "40 characters, not bytes");
  assert.match(page.run(`labelCheck("x".repeat(41)).why`), /at most 40 characters/);
});

test("notifications: in the installed console the sheet turns them on from a press, with the label, and off again", async () => {
  const b = pushBrowser();
  const y = pushYardd(pushRead([{ id: 3, label: "Mac, Safari", added_at: 1, last_sent_at: null, failing: false }]));
  const page = boot({ fixtures: false, fetch: y.fetch, standalone: true, globals: b.globals });
  await settle();
  assert.deepEqual(b.log.filter(l => l[0] === "register"), [["register", "sw.js"]]);
  await page.click({ dataset: { push: "sheet" } });
  const sheet = page.el("#sheet-body").innerHTML;
  assert.ok(page.el("#sheet").open);
  assert.match(sheet, /id="push-label" maxlength="40" value="iPhone, Safari"/);
  assert.match(sheet, /data-push="on">Turn on</);
  assert.doesNotMatch(sheet, /Add to Home Screen/);
  assert.equal(b.log.filter(l => l[0] === "permission").length, 0, "nothing is asked before the press");
  page.el("#push-label").value = "";
  await page.click({ dataset: { push: "on" } });
  assert.equal(page.el("#toast").textContent, "Name this device");
  assert.equal(y.sent.length, 0);
  assert.equal(b.log.filter(l => l[0] === "permission").length, 0);
  page.el("#push-label").value = " My phone ";
  await page.click({ dataset: { push: "on" } });
  assert.deepEqual(b.log.filter(l => l[0] === "permission" || l[0] === "subscribe"), [["permission"], ["subscribe", [1, 2, 3], true]]);
  assert.deepEqual(y.sent, [["POST", "api/push/subscriptions", { endpoint: "https://web.push.apple.com/QGabc", keys: { p256dh: "pk", auth: "au" }, label: "My phone" }]]);
  assert.equal(page.store.get("yard.push.device"), "7");
  assert.match(page.el("#sheet-body").innerHTML, /On for this device, as My phone/);
  assert.match(page.el("#sheet-body").innerHTML, /My phone<\/b> \(this device\)/);
  assert.match(page.el("#sheet-body").innerHTML, /data-push="off">Turn off</);
  // A poll while the page is in view names this device, so yardd sends it nothing.
  const headers = [];
  page.ctx.fetch = async (url, opt = {}) => { if (String(url) === "api/nav") headers.push(opt.headers); return y.fetch(url, opt); };
  await page.run("refresh()"); await settle();
  assert.equal(headers[0]["X-Yard-Visible"], "7");
  page.document.hidden = true;
  await page.run("load('nav')");
  assert.equal(headers[1]["X-Yard-Visible"], undefined, "not while the page is hidden");
  page.document.hidden = false;
  page.ctx.fetch = y.fetch;
  await page.click({ dataset: { push: "off" } });
  assert.deepEqual(y.sent.at(-1), ["DELETE", "api/push/subscriptions/7", null]);
  assert.equal(page.store.get("yard.push.device"), undefined);
  assert.ok(b.log.some(l => l[0] === "unsubscribe"));
  assert.match(page.el("#sheet-body").innerHTML, /data-push="on">Turn on</);
});

test("notifications: a device that refuses permission is not subscribed", async () => {
  const b = pushBrowser({ perm: "denied" });
  const y = pushYardd(pushRead());
  const page = boot({ fixtures: false, fetch: y.fetch, standalone: true, globals: b.globals });
  await settle();
  await page.click({ dataset: { push: "sheet" } });
  page.el("#push-label").value = "iPhone, Safari";
  await page.click({ dataset: { push: "on" } });
  assert.equal(b.log.filter(l => l[0] === "subscribe").length, 0);
  assert.equal(y.sent.length, 0);
  assert.match(page.el("#toast").textContent, /did not allow notifications/);
  assert.match(page.el("#sheet-body").innerHTML, /blocked for Yard in this device's settings/);
});

test("notifications: two quick switch changes are saved in order, so the older never lands last", async () => {
  const b = pushBrowser();
  const y = pushYardd(pushRead([{ id: 1, label: "iPhone, Safari", added_at: 1, last_sent_at: null, failing: false }]));
  let first = true, release;
  const gate = new Promise(r => { release = r; });
  const landed = [];
  const slow = async (url, opt = {}) => {
    const isSave = opt.method === "POST" && String(url).endsWith("api/push/settings");
    const mine = isSave && first;
    if (mine) { first = false; await gate; }
    const r = await y.fetch(url, opt);
    if (isSave) landed.push(JSON.parse(opt.body));
    return r;
  };
  const page = boot({ fixtures: false, fetch: slow, globals: b.globals });
  await settle();
  await page.click({ dataset: { push: "sheet" } });
  const set = (k, on) => { const i = page.el(`[data-pushset="${k}"]`); i.checked = on; i.dataset.pushset = k; page.change(i); };
  set("replies", true);
  set("alerts", false);
  await settle();
  release();
  await settle();
  await settle();
  assert.equal(landed.length, 2);
  assert.deepEqual(landed.at(-1), { permission: true, needs_you: true, alerts: false, replies: true }, "the last write carries both changes");
  assert.deepEqual(y.sent.at(-1)[2], landed.at(-1));
});

test("notifications: the sheet lists and removes devices, holds the four switches and sends a test", async () => {
  const b = pushBrowser();
  const y = pushYardd(pushRead([
    { id: 1, label: "iPhone, Safari", added_at: 1, last_sent_at: Date.now() - 60000, failing: false },
    { id: 2, label: "Mac <b>", added_at: 1, last_sent_at: null, failing: true },
  ]));
  const page = boot({ fixtures: false, fetch: y.fetch, globals: b.globals });
  await settle();
  await page.click({ dataset: { push: "sheet" } });
  let sheet = page.el("#sheet-body").innerHTML;
  assert.match(sheet, /<b>iPhone, Safari<\/b>/);
  assert.match(sheet, /Last sent to/);
  assert.match(sheet, /Mac &lt;b&gt;/);
  assert.match(sheet, /Nothing sent yet\. <span class="bad">Sends are failing/);
  assert.match(sheet, /data-push="remove" data-device="1"/);
  assert.match(sheet, /data-pushset="permission" checked>A role asks to run a command/);
  assert.match(sheet, /data-pushset="needs_you" checked>A thread needs you/);
  assert.match(sheet, /data-pushset="alerts" checked>An alert/);
  assert.match(sheet, /data-pushset="replies">Every reply in my threads/);
  assert.match(sheet, /data-push="test">Send a test</);
  page.el('[data-pushset="replies"]').checked = true;
  page.el('[data-pushset="replies"]').dataset.pushset = "replies";
  page.change(page.el('[data-pushset="replies"]'));
  await settle();
  assert.deepEqual(y.sent.at(-1), ["POST", "api/push/settings", { permission: true, needs_you: true, alerts: true, replies: true }]);
  await page.click({ dataset: { push: "test" }, disabled: false });
  assert.deepEqual(y.sent.at(-1), ["POST", "api/push/test", {}]);
  assert.match(page.el("#toast").textContent, /A test is on its way/);
  await page.click({ dataset: { push: "remove", device: "2" } });
  assert.deepEqual(y.sent.at(-1), ["DELETE", "api/push/subscriptions/2", null]);
  sheet = page.el("#sheet-body").innerHTML;
  assert.doesNotMatch(sheet, /Mac &lt;b&gt;/);
  assert.match(sheet, /iPhone, Safari/);
  assert.equal(b.log.filter(l => l[0] === "unsubscribe").length, 0, "another device's removal leaves this browser's subscription");
});

test("notifications: in a browser tab the sheet explains the install, and says where the contact goes", async () => {
  const b = pushBrowser();
  const y = pushYardd(pushRead());
  const page = boot({ fixtures: false, fetch: y.fetch, standalone: false, globals: b.globals });
  await settle();
  await page.click({ dataset: { push: "sheet" } });
  const sheet = page.el("#sheet-body").innerHTML;
  assert.match(sheet, /id="push-install"[^>]*>Notifications come only to Yard added to the Home Screen\. On an iPhone, open Yard in Safari, press Share, then Add to Home Screen/);
  assert.doesNotMatch(sheet, /data-push="on"/);
  assert.match(sheet, /id="push-contact"[^>]*>[^<]*Apple's, Google's or Mozilla's, a contact for the sender: <code>push_contact<\/code> in the config file\. That address goes to Apple, Google and Mozilla/);
  assert.match(sheet, /data-push="test" disabled>Send a test/, "a test needs a device");
  // Installed, with no contact set: it cannot be turned on, and the sheet says what to set.
  const y2 = pushYardd({ ...pushRead(), contact: false });
  const installed = boot({ fixtures: false, fetch: y2.fetch, standalone: true, globals: pushBrowser().globals });
  await settle();
  await installed.click({ dataset: { push: "sheet" } });
  assert.match(installed.el("#sheet-body").innerHTML, /id="push-nocontact"[^>]*>Notifications cannot be turned on until <code>push_contact<\/code> is set/);
  assert.doesNotMatch(installed.el("#sheet-body").innerHTML, /data-push="on"/);
  assert.match(installed.el("#sheet-body").innerHTML, /That address goes to Apple, Google and Mozilla/);
});

test("notifications: System shows the key's fingerprint and when it was made, and opens the sheet", async () => {
  const page = boot({ fixtures: true, fetch: down });
  const html = page.run(`pushCard(${JSON.stringify(fixture("push.json"))})`);
  assert.match(html, /<h3>Notifications<\/h3><p>On for 2 devices\.<\/p>/);
  assert.match(html, /<dt>Key<\/dt><dd><code id="push-fingerprint">3f9a 0c41 d27e 88b5<\/code><\/dd>/);
  assert.match(html, /<dt>Made<\/dt><dd>[^<,]+, \d\d:\d\d<\/dd>/);
  assert.match(html, /data-push="sheet">Notifications</);
  assert.match(page.run(`pushCard(${JSON.stringify({ ...fixture("push.json"), devices: [] })})`), /Off on every device/);
  assert.doesNotMatch(html, /push-app-off/, "an unset app setting is the sheet's, not System's");
  const refused = "Push to the app is off: [console] apns_key_file can be read by its group or others: make it readable by yardd alone (chmod 600)";
  assert.match(page.run(`pushCard(${JSON.stringify({ ...fixture("push.json"), app_off: refused, app_key_refused: true })})`), /id="push-app-off">Push to the app is off: \[console\] apns_key_file can be read/);
  page.run(`data.push = ${JSON.stringify(fixture("push.json"))}`);
  assert.match(page.run(`systemHtml(${JSON.stringify(fixture("system.json"))})`), /id="push-fingerprint">3f9a 0c41 d27e 88b5/);
  assert.ok(page.run(`systemSources().length === 0 && (state.view = "system", systemSources().includes("push"))`), "System polls the read");
});

test("notifications: the sheet says which app setting is unset, and never the key's path", async () => {
  const page = boot({ fixtures: true, fetch: down });
  page.run(`data.push = ${JSON.stringify(fixture("push.json"))}; pushSheet()`);
  assert.match(page.el("#sheet-body").innerHTML, /<h4>Devices<\/h4>.*id="push-app-off">Push to the app is off: set apns_key_id, apns_topic in \[console\]<\/p>/s);
  const mixed = [...fixture("push.json").devices, { id: 3, kind: "apns", label: "Owner iPhone, app", added_at: 1796200000000, last_sent_at: null, failing: false }];
  page.run(`data.push = ${JSON.stringify({ ...fixture("push.json"), devices: mixed })}; pushSheet()`);
  assert.doesNotMatch(page.el("#sheet-body").innerHTML, /Owner iPhone, app/, "the app's devices give way to the explanation while push to the app is off");
  assert.match(page.el("#sheet-body").innerHTML, /iPhone, Safari/, "the browsers' devices stay");
  page.run(`data.push = ${JSON.stringify({ ...fixture("push.json"), app_off: null, devices: mixed })}; pushSheet()`);
  assert.doesNotMatch(page.el("#sheet-body").innerHTML, /push-app-off/);
  assert.match(page.el("#sheet-body").innerHTML, /Owner iPhone, app/, "set up, the app's devices are listed");
});

test("notifications: the icon's badge follows the Needs you count and clears at zero", async () => {
  const b = pushBrowser();
  const nav = fixture("nav.json");
  const fetch = async url => String(url) === "api/nav" ? { ok: true, status: 200, text: async () => JSON.stringify(nav) } : down();
  const page = boot({ fixtures: false, fetch, globals: b.globals });
  await settle();
  assert.deepEqual(b.log.filter(l => l[0] === "badge"), [["badge", 5]]);
  await page.run("refresh()"); await settle();
  assert.deepEqual(b.log.filter(l => l[0] === "badge"), [["badge", 5]], "set again only when the count changes");
  nav.needs_you = 1;
  await page.run("refresh()"); await settle();
  nav.needs_you = 0;
  await page.run("refresh()"); await settle();
  assert.deepEqual(b.log.filter(l => l[0] === "badge"), [["badge", 5], ["badge", 1], ["badge", "clear"]]);
  // A browser without a badge is left alone.
  const bare = pushBrowser({ badge: false });
  boot({ fixtures: false, fetch, globals: bare.globals });
  await settle();
  assert.equal(bare.log.filter(l => l[0] === "badge").length, 0);
});

test("notifications: a press on a notification, sent to an open console, opens that thread", async () => {
  const b = pushBrowser();
  const page = boot({ fixtures: false, fetch: down, globals: b.globals });
  await settle();
  b.navigator.onSw({ data: { open: "#needs/topic/42" } });
  assert.equal(page.ctx.location.hash, "#needs/topic/42");
  b.navigator.onSw({ data: { open: "javascript:alert(1)" } });
  assert.equal(page.ctx.location.hash, "#needs/topic/42", "only a page route is followed");
});

/* The service worker, run against a stub of its global scope. */
function worker({ clients = [] } = {}) {
  const on = {}, shown = [], opened = [];
  const plain = v => JSON.parse(JSON.stringify(v));   // out of the worker's realm, for deepEqual
  const self = {
    addEventListener: (n, f) => { on[n] = f; },
    skipWaiting() {}, registration: { scope: "https://yard.example/", showNotification: async (title, opts) => { shown.push(plain([title, opts])); } },
    clients: { claim: async () => {}, matchAll: async () => clients, openWindow: async u => { opened.push(u); } },
  };
  vm.runInContext(fs.readFileSync(path.join(__dirname, "sw.js"), "utf8"), vm.createContext({ self, URL, JSON, Number }));
  const fire = async (name, e) => { let wait = Promise.resolve(); on[name]({ ...e, waitUntil: p => { wait = p; } }); await wait; };
  const push = data => fire("push", { data: data == null ? null : { json: () => JSON.parse(data) } });
  return { on, shown, opened, push, fire };
}

test("the service worker shows a notification for every push, with the role and the title, tagged by thread", async () => {
  const w = worker();
  await w.push(JSON.stringify({ role: "flywheel", title: "Merge the eval runner?", thread: 42 }));
  assert.deepEqual(w.shown[0], ["Flywheel", { body: "Merge the eval runner?", data: { url: "./#needs/topic/42" }, tag: "thread-42", renotify: true }]);
  await w.push(JSON.stringify({ role: "yard", title: "Test notification", thread: null }));
  assert.deepEqual(w.shown[1], ["Yard", { body: "Test notification", data: { url: "./#needs" } }], "no thread: no tag, opens Needs you");
  // A push it cannot read still shows one.
  for (const bad of ["not json", JSON.stringify({ title: "no role" }), JSON.stringify([1]), JSON.stringify({ role: "x", title: 5 }), null]) await w.push(bad);
  assert.equal(w.shown.length, 7);
  for (const s of w.shown.slice(2)) assert.deepEqual(s, ["Yard", { body: "Something new in Yard", data: { url: "./#needs" } }]);
  await w.push(JSON.stringify({ role: "design", title: "t", thread: "42; evil" }));
  assert.deepEqual(w.shown[7], ["Design", { body: "t", data: { url: "./#needs" } }], "a thread that is not a number is no tag and no link");
});

test("the service worker opens the thread on a press: in an open console, else in a new one", async () => {
  const msgs = [];
  const open = { url: "https://yard.example/#general", postMessage: m => msgs.push(JSON.parse(JSON.stringify(m))), focus: async () => { msgs.push("focus"); } };
  const w = worker({ clients: [{ url: "https://other.example/", postMessage: () => assert.fail("another origin") }, open] });
  let closed = 0;
  await w.fire("notificationclick", { notification: { data: { url: "./#needs/topic/42" }, close: () => closed++ } });
  assert.equal(closed, 1);
  assert.deepEqual(msgs, [{ open: "#needs/topic/42" }, "focus"]);
  assert.deepEqual(w.opened, []);
  const other = worker({ clients: [{ url: "https://yard.example/enrol", postMessage: () => assert.fail("not a console") }, { url: "https://yard.example/files/3", postMessage: () => assert.fail("not a console") }] });
  await other.fire("notificationclick", { notification: { data: { url: "./#needs/topic/9" }, close() {} } });
  assert.deepEqual(other.opened, ["https://yard.example/#needs/topic/9"], "a same-origin page that is not the console does not take the press");
  const none = worker();
  await none.fire("notificationclick", { notification: { data: { url: "./#needs/topic/7" }, close() {} } });
  assert.deepEqual(none.opened, ["https://yard.example/#needs/topic/7"]);
});
