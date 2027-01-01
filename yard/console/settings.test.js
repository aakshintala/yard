"use strict";
const assert = require("node:assert/strict"), fs = require("node:fs"), vm = require("node:vm");
const source = fs.readFileSync(__dirname + "/settings.js", "utf8");
class Node {
  constructor(tag, text = "") { this.tag = tag; this.text = text; this.children = []; this.attrs = {}; this.events = {}; this.disabled = false; }
  set textContent(v) { this.text = v; this.children = []; }
  get textContent() { return this.text + this.children.map(c => c.textContent).join(""); }
  setAttribute(k, v) { this.attrs[k] = v; if (k === "name" || k === "value") this[k] = v; }
  querySelectorAll(selector) {
    assert.equal(selector, "input[type=radio]");
    return this.children.flatMap(child => [...(child.tag === "input" && child.attrs.type === "radio" ? [child] : []), ...child.querySelectorAll(selector)]);
  }
  focus() { Node.focused = this; }
  append(...nodes) { this.children.push(...nodes); }
  replaceChildren(...nodes) { this.text = ""; this.children = nodes; }
  addEventListener(name, fn) { this.events[name] = fn; }
  click() { if (!this.disabled) return this.events.click?.(); }
}
const fixture = JSON.parse(fs.readFileSync(__dirname + "/fixtures/skills.json", "utf8"));
const settle = () => new Promise(resolve => setImmediate(resolve));
function setup(data = fixture, options = {}) {
  const app = new Node("main"), status = new Node("p"), open = new Node("button"), calls = [];
  let pack = structuredClone(data), fail = false, signedIn = !options.signIn;
  let releaseChallenge;
  const challengeHeld = options.holdChallenge ? new Promise(resolve => { releaseChallenge = resolve; }) : Promise.resolve();
  const assertion = { id: "credential", response: { signature: "signed" } };
  const requests = [];
  const PublicKeyCredential = { parseRequestOptionsFromJSON: key => { requests.push(key); return { parsed: key }; } };
  const navigator = { credentials: { get: async ({ publicKey }) => { assert.ok(publicKey.parsed); return { toJSON: () => assertion }; } } };
  const doc = { querySelector: s => ({ "#app": app, "#status": status, "#open": open })[s], createElement: t => new Node(t), createTextNode: t => new Node("text", t) };
  const response = (ok, value) => ({ ok, status: ok ? 200 : 400, json: async () => structuredClone(value) });
  const fetch = async (path, opts = {}) => {
    const body = opts.body && JSON.parse(opts.body); calls.push([path, body, opts.headers]);
    if (path === "/api/skills") return signedIn ? response(true, pack) : response(false, { error: "sign_in" });
    if (path === "/auth/login/options") return response(true, { publicKey: { challenge: "login" } });
    if (path === "/auth/login") { assert.deepEqual(body, { credential: assertion }); signedIn = true; return response(true, { ok: true }); }
    if (path === "/api/skills/diagnose/text") return response(true, { text: "A skill's text" });
    if (path === "/auth/challenge") { await challengeHeld; return response(true, options.signed ? { assertion: true, publicKey: { challenge: "write" } } : { id: "challenge", assertion: false }); }
    if (path === "/api/skills/set") {
      if (fail) return response(false, { error: "refused" });
      const role = pack.roles.find(r => `roles.${r.name}.skills` === body.target);
      if (body.value === "off") delete role.skills[body.skill]; else role.skills[body.skill] = body.value;
      return response(true, { ok: true });
    }
    throw Error(path);
  };
  vm.runInNewContext(source, { document: doc, fetch, console, PublicKeyCredential, navigator, btoa: s => Buffer.from(s, "binary").toString("base64") });
  const find = (node, pred) => pred(node) ? node : node.children.map(c => find(c, pred)).find(Boolean);
  const named = (node, text) => find(node, n => n.tag === "button" && n.text === text);
  return { app, status, open, calls, named, find, requests, assertion, releaseChallenge, fail: v => { fail = v; } };
}
(async () => {
  const a = setup(); a.open.click(); await settle();
  assert.match(a.app.textContent, /Roles.*Chief · 2 on · adds about 0 tokens.*example\/app, example\/service.*Build.*Code review · 1 on · adds about 1,100 tokens/);
  a.named(a.app, "Chief · 2 on · adds about 0 tokens").click();
  assert.match(a.app.textContent, /retiredNot in the collection/);
  const missing = a.find(a.app, n => n.tag === "section" && n.textContent.includes("retired"));
  assert(!a.named(missing, "Read"));
  const missingAlways = a.find(missing, n => n.tag === "input" && n.attrs.value === "always");
  assert.equal(missingAlways.disabled, true);
  a.find(missing, n => n.tag === "input" && n.attrs.value === "off").events.change(); await settle(); await settle();
  assert.equal(a.calls.filter(c => c[0] === "/api/skills/set").at(-1)[1].value, "off");
  assert(!a.app.textContent.includes("retired"));
  const search = a.find(a.app, n => n.tag === "input" && n.attrs.type === "search");
  search.value = "diagnose"; search.events.input(); assert(!a.app.textContent.includes("code-review"));
  a.named(a.app, "diagnose").click(); await settle(); await settle();
  const sent = a.calls.filter(c => c[0] === "/api/skills/set").at(-1);
  assert.deepEqual(sent[1], { target: "roles.chief.skills", skill: "diagnose", value: "useful" });
  assert.equal(sent[2]["X-Yard-Challenge"], "challenge"); assert.equal(a.status.textContent, "From the next job");
  a.fail(true);
  const section = a.find(a.app, n => n.tag === "section" && n.textContent.includes("diagnose"));
  const always = a.find(section, n => n.tag === "input" && n.attrs.value === "always");
  always.events.change(); await settle(); await settle();
  assert.match(a.status.textContent, /diagnose: refused/);
  const after = a.find(a.app, n => n.tag === "input" && n.attrs.value === "useful"); assert.equal(after.checked, true);
  a.fail(false);
  a.find(a.app, n => n.tag === "input" && n.attrs.value === "always").events.change(); await settle(); await settle();
  assert.equal(a.calls.filter(c => c[0] === "/api/skills/set").at(-1)[1].value, "always");
  assert.equal(a.find(a.app, n => n.tag === "input" && n.attrs.value === "always").checked, true);
  a.named(a.app, "Read").click(); await settle(); assert.match(a.app.textContent, /A skill's text/);

  // A passkey assertion covers the exact write; controls remain accessible and Read cannot trap navigation while waiting.
  const b = setup(fixture, { signed: true, signIn: true, holdChallenge: true });
  b.open.click(); await settle(); b.named(b.app, "Sign in").click(); await settle(); await settle();
  assert.equal(b.requests[0].challenge, "login");
  b.named(b.app, "Chief · 2 on · adds about 0 tokens").click();
  const searchB = b.find(b.app, n => n.tag === "input" && n.attrs.type === "search");
  assert.equal(searchB.attrs["aria-label"], "Search skills");
  const skill = b.find(b.app, n => n.tag === "section" && n.textContent.includes("diagnose"));
  assert.equal(b.named(skill, "diagnose").attrs["aria-label"], "Use diagnose when useful");
  assert.equal(b.named(skill, "Read").attrs["aria-label"], "Read diagnose");
  assert.equal(b.find(skill, n => n.tag === "fieldset").attrs["aria-label"], "Use diagnose");
  b.named(skill, "diagnose").click(); await settle();
  const pending = b.find(b.app, n => n.tag === "section" && n.textContent.includes("diagnose"));
  const readWhileSaving = b.named(pending, "Read");
  assert.equal(readWhileSaving.disabled, true);
  readWhileSaving.click(); assert(!b.app.textContent.includes("A skill's text"));
  b.releaseChallenge(); await settle(); await settle();
  const signedWrite = b.calls.find(c => c[0] === "/api/skills/set");
  const asked = b.calls.find(c => c[0] === "/auth/challenge")[1];
  assert.equal(asked.method, "POST"); assert.equal(asked.path, "/api/skills/set");
  assert.deepEqual(JSON.parse(asked.body), signedWrite[1]);
  assert.deepEqual(JSON.parse(Buffer.from(signedWrite[2]["X-Yard-Assertion"], "base64").toString()), b.assertion);
  assert.equal(b.requests[1].challenge, "write");
  assert.equal(Node.focused.name, "skill-diagnose");
  assert.equal(Node.focused.value, "useful");
  assert.equal(Node.focused.checked, true);
  const doneSection = b.find(b.app, n => n.tag === "section" && n.textContent.includes("diagnose"));
  assert.equal(b.named(doneSection, "Read").disabled, false);
  b.named(doneSection, "Read").click(); await settle();
  assert.equal(b.named(b.app, "Back").disabled, false);
  b.named(b.app, "Back").click(); assert.match(b.app.textContent, /Search skills|diagnose/);
  const empty = setup({ configured: false, skills: [], roles: [], pipelines: [] }); empty.open.click(); await settle();
  assert.match(empty.app.textContent, /No skill collection is set up/); assert(!empty.app.textContent.includes("Roles"));
  console.log("settings.test.js: grouping, searching, signed save, rollback, missing and empty collection pass");
})().catch(e => { console.error(e); process.exitCode = 1; });
