"use strict";
const assert = require("node:assert/strict"), fs = require("node:fs"), vm = require("node:vm");
const source = fs.readFileSync(__dirname + "/settings.js", "utf8");
class Node {
  constructor(tag, text = "") { this.tag = tag; this.text = text; this.children = []; this.attrs = {}; this.events = {}; this.disabled = false; }
  set textContent(v) { this.text = v; this.children = []; }
  get textContent() { return this.text + this.children.map(c => c.textContent).join(""); }
  setAttribute(k, v) { this.attrs[k] = v; }
  append(...nodes) { this.children.push(...nodes); }
  replaceChildren(...nodes) { this.text = ""; this.children = nodes; }
  addEventListener(name, fn) { this.events[name] = fn; }
  click() { if (!this.disabled) return this.events.click?.(); }
}
const fixture = JSON.parse(fs.readFileSync(__dirname + "/fixtures/skills.json", "utf8"));
const settle = () => new Promise(resolve => setImmediate(resolve));
function setup(data = fixture) {
  const app = new Node("main"), status = new Node("p"), open = new Node("button"), calls = [];
  let pack = structuredClone(data), fail = false;
  const doc = { querySelector: s => ({ "#app": app, "#status": status, "#open": open })[s], createElement: t => new Node(t), createTextNode: t => new Node("text", t) };
  const response = (ok, value) => ({ ok, status: ok ? 200 : 400, json: async () => structuredClone(value) });
  const fetch = async (path, opts = {}) => {
    const body = opts.body && JSON.parse(opts.body); calls.push([path, body, opts.headers]);
    if (path === "/api/skills") return response(true, pack);
    if (path === "/api/skills/diagnose/text") return response(true, { text: "A skill's text" });
    if (path === "/auth/challenge") return response(true, { id: "challenge", assertion: false });
    if (path === "/api/skills/set") {
      if (fail) return response(false, { error: "refused" });
      const role = pack.roles.find(r => `roles.${r.name}.skills` === body.target);
      if (body.value === "off") delete role.skills[body.skill]; else role.skills[body.skill] = body.value;
      return response(true, { ok: true });
    }
    throw Error(path);
  };
  vm.runInNewContext(source, { document: doc, fetch, console });
  const find = (node, pred) => pred(node) ? node : node.children.map(c => find(c, pred)).find(Boolean);
  const named = (node, text) => find(node, n => n.tag === "button" && n.text === text);
  return { app, status, open, calls, named, find, fail: v => { fail = v; } };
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
  const empty = setup({ configured: false, skills: [], roles: [], pipelines: [] }); empty.open.click(); await settle();
  assert.match(empty.app.textContent, /No skill collection is set up/); assert(!empty.app.textContent.includes("Roles"));
  console.log("settings.test.js: grouping, searching, signed save, rollback, missing and empty collection pass");
})().catch(e => { console.error(e); process.exitCode = 1; });
