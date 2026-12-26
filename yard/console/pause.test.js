"use strict";
/* Runs pause.js, the break-glass pause page, against a stub page, with no browser and no dependency. Run by check.sh. */
const vm = require("node:vm");
const fs = require("node:fs");
const path = require("node:path");
const assert = require("node:assert/strict");

const src = fs.readFileSync(path.join(__dirname, "pause.js"), "utf8");
const tick = () => new Promise(r => setTimeout(r, 0));
const settle = async () => { for (let i = 0; i < 20; i++) await tick(); };
const reply = (status, j) => ({ ok: status >= 200 && status < 300, status, json: async () => j });

/* The page as yardd serves it: signed in it holds the state line and the buttons, else only #signin.
   `answer(path, body, headers)` stands in for yardd; `confirms` answers each confirm() in turn. */
function boot({ signedIn = true, answer, confirms = [], system, outage = null, statusFails = false }) {
  const ids = signedIn ? ["#state", "#outage", "#why", "#reason", "#pause", "#resume", "#status"] : ["#signin", "#status"];
  const els = {};
  for (const id of ids) els[id] = { textContent: "", value: "", hidden: false, disabled: false, addEventListener(n, f) { this[n] = f; } };
  const calls = [], asked = [], loc = { reloaded: 0, reload() { this.reloaded++; } };
  let sys = system;
  const timers = [];
  // The clock is fixed, so the time the state line shows does not depend on the day the test runs.
  class FixedDate extends Date { static now() { return NOW; } constructor(...a) { a.length ? super(...a) : super(NOW); } }
  const ctx = vm.createContext({
    Date: FixedDate, setInterval: (f, ms) => timers.push([f, ms]),
    document: { querySelector: s => els[s] || null }, JSON, Promise, Error, String, TextEncoder, btoa, location: loc,
    PublicKeyCredential: { parseRequestOptionsFromJSON: o => o },
    navigator: { credentials: { get: async o => ({ toJSON: () => ({ id: "cred", for: o.publicKey.challenge }) }) } },
    confirm: text => { asked.push(text); return confirms.shift(); },
    fetch: async (p, opt = {}) => {
      if (p === "/api/system") return reply(200, { launching: sys });
      if (p === "/api/status") {
        if (statusFails) throw new Error("connection refused");
        return reply(200, { outage });
      }
      const body = typeof opt.body === "string" ? JSON.parse(opt.body) : null;
      calls.push([p, body, opt.headers]);
      const r = answer(p, body, opt.headers);
      if (r.system) sys = r.system;
      return r.reply;
    }
  });
  vm.runInContext(src, ctx);
  return { els, calls, asked, loc, timers, run: code => vm.runInContext(code, ctx), set: s => { sys = s; } };
}
const NOW = new Date(2026, 11, 15, 12, 0).getTime();
const RUNNING = { on: true, paused_by: null, reason: null, since: null };
const at = (h, m) => new Date(2026, 11, 15, h, m).getTime();
const PAUSED = { on: false, paused_by: "owner", reason: "the app is down", since: at(9, 5) };
/* yardd with signed_writes off: a challenge for every press, then the press. */
const challenges = handle => (p, body, headers) => {
  if (p === "/auth/challenge") return { reply: reply(200, { id: `c-${body.body}`, assertion: false }) };
  assert.equal(headers["X-Yard-Challenge"], `c-${JSON.stringify(body)}`, "the press carries its own challenge");
  return handle(p, body);
};

const cases = [];
const test = (name, fn) => cases.push([name, fn]);

test("the outage line shows as yardd gives it, is hidden with no outage, and is read again each minute", async () => {
  const text = "Nothing ran from 2026-12-02 12:26 am PST to 2026-12-02 1:26 am PST.";
  const shown = boot({ system: RUNNING, outage: { from: 1, to: 2, text }, answer: () => assert.fail("no write") });
  await settle();
  assert.equal(shown.els["#outage"].textContent, text);
  assert.equal(shown.els["#outage"].hidden, false);
  assert.ok(shown.timers.some(([, ms]) => ms === 60000), "read again once a minute");
  const none = boot({ system: RUNNING, outage: null, answer: () => assert.fail("no write") });
  await settle();
  assert.equal(none.els["#outage"].hidden, true);
  assert.equal(none.els["#outage"].textContent, "");
});

test("a failed outage read hides the line and leaves the state line and buttons working", async () => {
  const page = boot({ system: RUNNING, statusFails: true, answer: () => assert.fail("no write") });
  await settle();
  assert.equal(page.els["#outage"].hidden, true);
  assert.equal(page.els["#state"].textContent, "Running");
  assert.equal(page.els["#pause"].hidden, false);
});


test("the state line reads Running, or who paused, since when and why", async () => {
  const page = boot({ system: RUNNING, answer: () => assert.fail("no write") });
  await settle();
  assert.equal(page.els["#state"].textContent, "Running");
  assert.equal(page.els["#pause"].hidden, false);
  assert.equal(page.els["#why"].hidden, false);
  assert.equal(page.els["#resume"].hidden, true);
  const now = at(12, 0);
  const line = l => page.run(`stateLine(${JSON.stringify(l)}, ${now})`);
  assert.equal(line(PAUSED), "Paused by you since 09:05: the app is down");
  assert.equal(line({ ...PAUSED, paused_by: "flywheel", reason: null }), "Paused by flywheel since 09:05");
  assert.equal(line({ ...PAUSED, paused_by: "red-main", since: new Date(2026, 10, 28, 4, 10).getTime() }), "Paused by a red main branch since 28 Nov 04:10: the app is down");
  const paused = boot({ system: PAUSED, answer: () => assert.fail("no write") });
  await settle();
  assert.match(paused.els["#state"].textContent, /^Paused by you since \d\d:\d\d: the app is down$/);
  assert.equal(paused.els["#pause"].hidden, true);
  assert.equal(paused.els["#why"].hidden, true);
  assert.equal(paused.els["#resume"].hidden, false);
});

test("Pause sends the reason under its challenge and redraws the line", async () => {
  const page = boot({ system: RUNNING, answer: challenges((p, body) => {
    assert.equal(p, "/api/actions/pause");
    return { reply: reply(200, { ok: true, text: "Launching paused" }), system: { ...PAUSED, reason: body.reason } };
  }) });
  await settle();
  page.els["#reason"].value = "  the app is down ";
  page.els["#pause"].click();
  await settle();
  assert.deepEqual(page.calls.map(c => [c[0], c[1]]), [
    ["/auth/challenge", { method: "POST", path: "/api/actions/pause", body: '{"reason":"the app is down"}' }],
    ["/api/actions/pause", { reason: "the app is down" }]
  ]);
  assert.equal(page.els["#status"].textContent, "Launching paused");
  assert.match(page.els["#state"].textContent, /^Paused by you since \d\d:\d\d: the app is down$/);
  assert.equal(page.els["#pause"].disabled, false);
  // No reason: an empty body. Over 200 bytes: nothing is sent.
  const bare = boot({ system: RUNNING, answer: challenges(() => ({ reply: reply(200, { ok: true, text: "Launching paused" }) })) });
  await settle();
  bare.els["#pause"].click();
  await settle();
  assert.deepEqual(bare.calls[1][1], {});
  const long = boot({ system: RUNNING, answer: () => assert.fail("nothing is sent") });
  await settle();
  long.els["#reason"].value = "é".repeat(101);
  long.els["#pause"].click();
  await settle();
  assert.equal(long.els["#status"].textContent, "Not sent: at most 200 bytes");
});

test("with signed_writes on, the press carries the passkey's assertion", async () => {
  const page = boot({ system: RUNNING, answer: (p, body, headers) => p === "/auth/challenge"
    ? { reply: reply(200, { assertion: true, publicKey: { challenge: "k" } }) }
    : (assert.equal(JSON.parse(Buffer.from(headers["X-Yard-Assertion"], "base64").toString()).for, "k"), { reply: reply(200, { ok: true, text: "Launching paused" }) }) });
  await settle();
  page.els["#pause"].click();
  await settle();
  assert.equal(page.els["#status"].textContent, "Launching paused");
});

test("Resume shows yardd's reasons and sends confirm only once the owner says yes", async () => {
  const answer = challenges((p, body) => body.confirm
    ? { reply: reply(200, { ok: true, text: "Launching resumed" }), system: RUNNING }
    : { reply: reply(409, { ok: false, error: "confirm", detail: ["Launching was paused: the app is down"] }) });
  const no = boot({ system: PAUSED, answer, confirms: [false] });
  await settle();
  no.els["#resume"].click();
  await settle();
  assert.deepEqual(no.asked, ["Launching was paused: the app is down\n\nResume anyway?"]);
  assert.deepEqual(no.calls.map(c => c[1]), [{ method: "POST", path: "/api/actions/resume", body: "{}" }, {}]);
  assert.equal(no.els["#status"].textContent, "Not resumed.");
  const yes = boot({ system: PAUSED, answer, confirms: [true] });
  await settle();
  yes.els["#resume"].click();
  await settle();
  assert.deepEqual(yes.calls.map(c => c[1]), [
    { method: "POST", path: "/api/actions/resume", body: "{}" }, {},
    { method: "POST", path: "/api/actions/resume", body: '{"confirm":true}' }, { confirm: true }
  ], "the confirmed press takes a new challenge");
  assert.equal(yes.els["#status"].textContent, "Launching resumed");
  assert.equal(yes.els["#state"].textContent, "Running");
});

test("the open page reads the state again, so another's pause or resume shows", async () => {
  const page = boot({ system: RUNNING, answer: () => assert.fail("no write") });
  await settle();
  assert.equal(page.timers.length, 2, "the state's read and the outage's");
  page.set(PAUSED);
  page.timers.find(([, ms]) => ms === 5000)[0]();
  await settle();
  assert.equal(page.els["#state"].textContent, "Paused by you since 09:05: the app is down");
  assert.equal(page.els["#pause"].hidden, true);
  assert.equal(page.els["#resume"].hidden, false);
});

test("a press whose answer is lost is an unknown outcome, and the state is read again", async () => {
  const page = boot({ system: RUNNING, answer: (p, body) => {
    if (p === "/auth/challenge") return { reply: reply(200, { id: "c", assertion: false }) };
    page.set(PAUSED);   // yardd took the press, the answer never came back
    throw new Error("connection lost");
  } });
  await settle();
  page.els["#pause"].click();
  await settle();
  assert.match(page.els["#status"].textContent, /^Unknown whether it was sent \(connection lost\)/);
  assert.doesNotMatch(page.els["#status"].textContent, /^Not sent/);
  assert.equal(page.els["#state"].textContent, "Paused by you since 09:05: the app is down");
});

test("a write refused for want of a session says to sign in and changes nothing", async () => {
  for (const at of ["/auth/challenge", "/api/actions/pause"]) {
    const page = boot({ system: RUNNING, answer: (p, body) => p === at
      ? { reply: reply(401, { ok: false, error: "sign_in", detail: "sign in with your passkey" }) }
      : challenges(() => assert.fail("not reached"))(p, body, { "X-Yard-Challenge": `c-${JSON.stringify(body)}` }) });
    await settle();
    page.els["#pause"].click();
    await settle();
    assert.equal(page.els["#status"].textContent, "Not sent: you are not signed in. Reload this page to sign in.", at);
    assert.equal(page.els["#state"].textContent, "Running");
  }
});

test("with no session the page signs in with the passkey and reloads", async () => {
  const good = boot({ signedIn: false, answer: p => ({ reply: reply(200, p === "/auth/login/options" ? { publicKey: { challenge: "v" } } : { ok: true }) }) });
  await good.els["#signin"].click();
  assert.deepEqual(good.calls.map(c => [c[0], c[1]]), [["/auth/login/options", {}], ["/auth/login", { credential: { id: "cred", for: "v" } }]]);
  assert.equal(good.loc.reloaded, 1);
  const bad = boot({ signedIn: false, answer: p => ({ reply: p === "/auth/login/options" ? reply(200, { publicKey: { challenge: "v" } }) : reply(401, { ok: false, error: "sign_in", detail: "that passkey is not this Yard's" }) }) });
  await bad.els["#signin"].click();
  assert.equal(bad.loc.reloaded, 0);
  assert.equal(bad.els["#status"].textContent, "Not signed in: that passkey is not this Yard's");
  assert.equal(bad.els["#signin"].disabled, false);
});

(async () => {
  let failed = 0;
  for (const [name, fn] of cases) {
    try { await fn(); console.log(`ok - ${name}`); }
    catch (e) { failed++; console.log(`not ok - ${name}\n${e.stack}`); }
  }
  if (failed) { console.log(`${failed} of ${cases.length} failed`); process.exit(1); }
  console.log(`${cases.length} passed`);
})();
