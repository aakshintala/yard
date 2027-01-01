"use strict";
/* The Skills page uses the same signed, one-skill settings write as the app. */
const app = document.querySelector("#app"), status = document.querySelector("#status");
let pack, target, page = "settings", query = "", busy = false;
const say = s => { status.textContent = s; };
function el(tag, text, attrs = {}) {
  const node = document.createElement(tag);
  if (text != null) node.textContent = text;
  for (const [k, v] of Object.entries(attrs)) node.setAttribute(k, v);
  return node;
}
function button(text, action, label) {
  const b = el("button", text, { type: "button" });
  if (label) b.setAttribute("aria-label", label);
  b.addEventListener("click", action); return b;
}
function heading(title, back) {
  app.replaceChildren();
  if (back) { const b = button("Back", back); b.disabled = busy; app.append(b); }
  app.append(el("h1", title));
}
async function json(path, options = {}) {
  const r = await fetch(path, options), data = await r.json().catch(() => ({}));
  if (!r.ok) throw new Error(data.detail || data.error || `HTTP ${r.status}`);
  return data;
}
function post(path, body, headers = {}) {
  return json(path, { method: "POST", headers: { "Content-Type": "application/json", Accept: "application/json", ...headers }, body: typeof body === "string" ? body : JSON.stringify(body) });
}
async function passkey(key) {
  if (typeof PublicKeyCredential === "undefined" || !PublicKeyCredential.parseRequestOptionsFromJSON) throw new Error("Passkeys need a supported browser and HTTPS");
  return (await navigator.credentials.get({ publicKey: PublicKeyCredential.parseRequestOptionsFromJSON(key) })).toJSON();
}
async function signIn() {
  try {
    const options = await post("/auth/login/options", {});
    await post("/auth/login", { credential: await passkey(options.publicKey) });
    await load();
  } catch (e) { say(`Not signed in: ${e.message}`); }
}
async function load() {
  try { pack = await json("/api/skills", { headers: { Accept: "application/json" } }); say(""); list(); }
  catch (e) {
    heading("Skills", settings); app.append(el("p", `Could not read skills: ${e.message}`), button("Retry", load), button("Sign in", signIn));
  }
}
function settings() { page = "settings"; say(""); heading("Settings", null); app.append(button("Skills", load)); }
function counts(selections) {
  const values = Object.entries(selections), bytes = values.reduce((sum, [name, value]) => sum + (value === "always" ? (pack.skills.find(s => s.name === name)?.bytes || 0) : 0), 0);
  return `${values.length} on · adds about ${Math.round(bytes / 400) * 100}`.replace(/(\d+)$/, n => Number(n).toLocaleString()) + " tokens";
}
function list() {
  page = "list"; heading("Skills", settings);
  if (!pack.configured) { app.append(el("p", "No skill collection is set up")); return; }
  const roles = [...pack.roles].sort((a, b) => a.display_name.localeCompare(b.display_name));
  if (roles.length) app.append(el("h2", "Roles"));
  for (const role of roles) addTarget(role.display_name, `roles.${role.name}.skills`, role.skills);
  for (const pipeline of pack.pipelines) {
    app.append(el("h2", pipeline.repos.join(", ") || pipeline.name));
    for (const node of pipeline.nodes) addTarget(node.label.charAt(0).toUpperCase() + node.label.slice(1), `pipeline.${pipeline.name}.${node.name}.skills`, node.skills);
  }
}
function addTarget(name, key, skills) {
  const b = button(`${name} · ${counts(skills)}`, () => { target = { name, key, skills }; query = ""; selections(); });
  b.className = "row"; app.append(b);
}
function selections(focusSkill = null) {
  page = "target"; heading(target.name, () => { say(""); load(); });
  const search = el("input", null, { type: "search", placeholder: "Search skills", "aria-label": "Search skills" });
  search.value = query; app.append(search);
  const results = el("div"); app.append(results);
  const render = () => {
    results.replaceChildren();
    const skills = [...pack.skills, ...Object.keys(target.skills).filter(name => !pack.skills.some(s => s.name === name)).map(name => ({ name, description: "Not in the collection", missing: true }))];
    const found = skills.filter(s => `${s.name} ${s.description}`.toLowerCase().includes(query.toLowerCase()));
    if (!found.length) results.append(el("p", "No skills match"));
    for (const skill of found) {
      const section = el("section"), value = target.skills[skill.name] || "off";
      const name = button(skill.name, () => save(skill.name, "useful"), value === "off" ? `Use ${skill.name} when useful` : skill.name);
      name.disabled = value !== "off" || busy || !!skill.missing;
      section.append(name, el("span", skill.description, { class: "description" }));
      if (!skill.missing) {
        const read = button("Read", () => text(skill.name), `Read ${skill.name}`);
        read.disabled = busy; section.append(read);
      }
      const field = el("fieldset", null, { "aria-label": `Use ${skill.name}` });
      for (const [v, label] of [["off", "Off"], ["useful", "When useful"], ["always", "Always"]]) {
        if (skill.missing && v !== "off" && v !== value) continue;
        const wrap = el("label"), input = el("input", null, { type: "radio", name: `skill-${skill.name}`, value: v });
        input.checked = value === v; input.disabled = busy || (!!skill.missing && v !== "off");
        input.addEventListener("change", () => save(skill.name, v)); wrap.append(input, document.createTextNode(label)); field.append(wrap);
      }
      section.append(field); results.append(section);
    }
  };
  search.addEventListener("input", () => { query = search.value; render(); }); render();
  if (focusSkill && results.querySelectorAll) {
    const selected = [...results.querySelectorAll("input[type=radio]")].find(input => input.name === `skill-${focusSkill}` && input.checked && !input.disabled);
    if (selected) selected.focus();
  }
}
async function save(skill, value) {
  if (busy) return;
  busy = true;
  const previous = target.skills[skill];
  if (value === "off") delete target.skills[skill]; else target.skills[skill] = value;
  selections(); say("Saving…");
  try {
    const path = "/api/skills/set", body = JSON.stringify({ target: target.key, skill, value });
    const challenge = await post("/auth/challenge", { method: "POST", path, body });
    const headers = challenge.assertion === true ? { "X-Yard-Assertion": btoa(JSON.stringify(await passkey(challenge.publicKey))) } : { "X-Yard-Challenge": challenge.id };
    const answer = await post(path, body, headers);
    if (!answer.ok) throw new Error(answer.error || "The save was refused");
    try {
      const fresh = await json("/api/skills", { headers: { Accept: "application/json" } });
      pack = fresh;
      const entry = target.key.startsWith("roles.") ? fresh.roles.find(r => `roles.${r.name}.skills` === target.key) : fresh.pipelines.flatMap(p => p.nodes.map(n => ({ ...n, key: `pipeline.${p.name}.${n.name}.skills` }))).find(n => n.key === target.key);
      if (entry) target.skills = entry.skills;
      say("From the next job");
    } catch (e) { say(`Saved for the next job, but could not refresh: ${e.message}`); }
  } catch (e) {
    if (previous) target.skills[skill] = previous; else delete target.skills[skill];
    say(`${skill}: ${e.message}`);
  } finally { busy = false; if (page === "target") selections(skill); }
}
async function text(name) {
  page = "text"; heading(name, selections); app.append(el("p", "Reading…"));
  try { const data = await json(`/api/skills/${encodeURIComponent(name)}/text`); if (page === "text") { heading(name, selections); app.append(el("pre", data.text)); } }
  catch (e) { if (page === "text") { heading(name, selections); app.append(el("p", `Could not read skill: ${e.message}`), button("Retry", () => text(name))); } }
}
document.querySelector("#open").addEventListener("click", load);
