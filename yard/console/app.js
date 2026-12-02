"use strict";
/* Yard console. Reads the API described in docs/design/console-api.md.
   ?fixtures=1 reads fixtures/<name>.json instead and sends nothing. */

const FIXTURES = new URLSearchParams(location.search).get("fixtures") === "1";
const POLL_MS = 10000;
const state = { tab: "needs", tseg: "flight", afilter: "all", detail: null };
const data = {};   // endpoint name -> parsed JSON
const raw = {};    // endpoint name -> response text, to skip redraws when nothing changed
const errors = {}; // endpoint name -> message of the last failed load
let updatedAt = null;
let lastFocus = null;

/* ---------- loading ---------- */
const source = name => FIXTURES ? `fixtures/${name}.json` : `api/${name}`;
async function load(name) {
  try {
    const r = await fetch(source(name), { cache: "no-store", headers: { Accept: "application/json" } });
    if (!r.ok) throw new Error(`HTTP ${r.status}`);
    const text = await r.text();
    const parsed = JSON.parse(text);
    delete errors[name];
    if (raw[name] === text) return false;
    raw[name] = text; data[name] = parsed;
    return true;
  } catch (e) {
    errors[name] = e.message;
    return true;
  }
}
const TAB_SOURCE = { needs: "needs-you", tickets: "tickets", roles: "roles", activity: "activity", system: "system" };
function detailSource() {
  const d = state.detail;
  return !d ? null : d.kind === "t" ? `tickets/${d.id}` : d.kind === "r" ? `roles/${d.id}` : "needs-you";
}
/* Polls what is on screen, plus needs-you for the tab badge. */
let loading = false, again = false;
async function refresh() {
  if (loading) { again = true; return; }   // what is on screen may have changed: run once more when this pass ends
  loading = true;
  try {
    do {
      again = false;
      const names = new Set(["needs-you", TAB_SOURCE[state.tab]]);
      if (state.detail) names.add(detailSource());
      const changed = await Promise.all([...names].map(load));
      if (![...names].some(n => errors[n])) updatedAt = Date.now();
      if (changed.some(Boolean)) { render(); renderDetail(false); }
      renderFoot();
    } while (again);
  } finally { loading = false; }
}
setInterval(() => { if (!document.hidden && !$("#sheet").open) refresh(); }, POLL_MS);
document.addEventListener("visibilitychange", () => { if (!document.hidden) refresh(); });

/* ---------- writes ---------- */
/* Resolves true when yardd accepted the write. */
async function send(path, body, done) {
  if (FIXTURES) { toast("fixtures: nothing was sent"); return false; }
  try {
    const r = await fetch(`api/${path}`, { method: "POST", headers: { "Content-Type": "application/json", Accept: "application/json" }, body: JSON.stringify(body) });
    const j = await r.json().catch(() => ({}));
    if (!r.ok || !j.ok) { toast(`Not sent: ${j.error || "HTTP " + r.status}`); return false; }
    toast(j.text || done);
    refresh();
    return true;
  } catch (e) { toast(`Not sent: ${e.message}`); return false; }
}

/* ---------- helpers ---------- */
const $ = s => document.querySelector(s);
const esc = s => String(s == null ? "" : s).replace(/[&<>"']/g, c => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
const hm = ms => ms == null ? "" : new Date(ms).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", hour12: false });
const qid = id => `Q-${id}`;
const TONE = { normal: "", warn: "amber", bad: "red", good: "green" };
const tagFor = k => ({ decision: "green", alert: "red", report: "plain" }[k] || "plain");
const roleTag = q => q.keep_list ? "red" : "amber";
const httpsOnly = u => typeof u === "string" && u.startsWith("https://") ? u : null;
const failed = name => `<div class="list"><div class="empty">${errors[name] ? `Could not load: ${esc(errors[name])}` : "Loading…"}</div></div>`;

function toast(msg) {
  const t = $("#toast"); t.textContent = msg; t.hidden = false;
  clearTimeout(toast.h); toast.h = setTimeout(() => { t.hidden = true; }, 2600);
}
function renderFoot() {
  const f = $("#foot");
  const errs = Object.entries(errors);
  f.classList.toggle("err", errs.length > 0);
  f.textContent = errs.length
    ? `Could not reach yardd (${errs[0][1]}).${updatedAt ? ` Showing data from ${hm(updatedAt)}.` : ""}`
    : FIXTURES ? "Fixtures: fake data. Nothing is sent." : updatedAt ? `Updated ${hm(updatedAt)}` : "";
}
function postHtml(p) {
  const body = p.kind === "report"
    ? `<ul class="facts">${p.lines.map(b => `<li>${esc(b)}</li>`).join("")}</ul>`
    : p.lines.map(b => `<div class="pos">${esc(b)}</div>`).join("");
  const d = p.decision;
  const by = d ? `<div class="by">Decided by ${esc(p.sender)} ${hm(p.at)}; ${d.ratified_by ? `ratified by ${esc(d.ratified_by)} ${hm(d.ratified_at)}` : "not yet ratified"}</div>` : "";
  return body + by;
}
function noteState(n) {
  if (n.state === "delivered") return `<span class="tag amber">delivered</span><span class="meta">not read yet</span>`;
  if (n.state === "read") return `<span class="tag">read</span><span class="meta">${hm(n.read_at)}</span>`;
  const l = n.led_to;
  return `<span class="tag green">done</span><span class="meta">${l ? `${esc(l.kind)} ${hm(l.at)}: ${esc(l.text)}` : ""}</span>`;
}

/* ---------- tabs ---------- */
const ICONS = {
  needs: '<path d="M12 3a6 6 0 0 0-6 6v4l-2 3h16l-2-3V9a6 6 0 0 0-6-6z"/><path d="M10 19a2 2 0 0 0 4 0"/>',
  tickets: '<rect x="4" y="4" width="16" height="16" rx="2"/><path d="M8 9h8M8 13h8M8 17h5"/>',
  roles: '<circle cx="8" cy="9" r="3"/><circle cx="16" cy="9" r="3"/><path d="M3 19c0-3 2-5 5-5s5 2 5 5M13 19c0-3 1.5-5 4-5s4 2 4 5"/>',
  activity: '<path d="M3 12h4l3-7 4 14 3-7h4"/>',
  system: '<rect x="4" y="4" width="16" height="6" rx="1.5"/><rect x="4" y="14" width="16" height="6" rx="1.5"/><path d="M8 7h.01M8 17h.01"/>'
};
const TABS = [["needs", "Needs you"], ["tickets", "Tickets"], ["roles", "Roles"], ["activity", "Activity"], ["system", "System"]];
const openCount = () => data["needs-you"] ? data["needs-you"].questions.length : 0;

function renderTabs() {
  const n = openCount();
  $("#tabbar").innerHTML = TABS.map(([k, label]) => `<button type="button" data-tab="${k}" ${state.tab === k ? 'aria-current="page"' : ""}>
      <svg viewBox="0 0 24 24" aria-hidden="true">${ICONS[k]}</svg>${label}
      ${k === "needs" && n ? `<span class="badge" aria-label="${n} open">${n}</span>` : ""}</button>`).join("");
}
function subtitle() {
  const d = data[TAB_SOURCE[state.tab]];
  if (!d) return "";
  switch (state.tab) {
    case "needs": return openCount() ? `${openCount()} open` : "";
    case "tickets": return [...new Set(d.tickets.map(t => t.repo))].join(", ");
    case "roles": return `${d.roles.length} roles`;
    case "activity": return "today";
    case "system": return d.launching.on ? "launching on" : "launching paused";
  }
}
function render() {
  renderTabs();
  const title = TABS.find(t => t[0] === state.tab)[1];
  $("#screen-title").textContent = title;
  document.title = `${title} · Yard console`;
  $("#screen-sub").textContent = subtitle();
  const name = TAB_SOURCE[state.tab];
  $("#main").innerHTML = data[name] ? SCREENS[state.tab](data[name]) : failed(name);
}

/* ---------- screens ---------- */
const SCREENS = {
  needs(d) {
    const qs = [...d.questions].sort((a, b) => a.at - b.at);
    let h = `<h2 class="sec">Questions, oldest first</h2>`;
    h += qs.length ? `<div class="list">${qs.map(q => `
      <button class="row" type="button" data-open="q" data-id="${esc(q.id)}">
        <div class="l1"><span class="tag ${roleTag(q)}">${esc(q.from)}</span>
        <span class="id">${qid(q.id)}</span><span class="meta">${q.ticket ? `${esc(q.ticket)} · ${esc(q.topic)}` : esc(q.topic)}</span><span class="meta" style="margin-left:auto">${hm(q.at)}</span></div>
        <div class="title" style="margin-top:4px">${esc(q.title)}</div>
        ${q.keep_list ? '<div class="meta">Keep list: needs your approval</div>' : ""}
      </button>`).join("")}</div>`
      : `<div class="list"><div class="empty">Nothing needs you.</div></div>`;
    const label = a => a.kind === "note" ? ["amber", "note unread"] : { open: ["amber", "open"], info: ["plain", "info"], clear: ["green", "clear"] }[a.state];
    h += `<h2 class="sec">Alerts</h2><div class="list">${d.alerts.length ? d.alerts.map(a => {
      const [tone, text] = label(a);
      const inner = `<div class="l1"><span class="meta">${hm(a.at)}</span><span class="tag ${tone}">${text}</span></div><div class="pos">${esc(a.text)}</div>`;
      if (a.role) return `<button class="row" type="button" data-open="r" data-id="${esc(a.role)}">${inner}</button>`;
      if (a.ticket) return `<button class="row" type="button" data-open="t" data-id="${esc(a.ticket)}">${inner}</button>`;
      return `<div class="row">${inner}</div>`;
    }).join("") : `<div class="row meta">None.</div>`}</div>`;
    return h;
  },
  tickets(d) {
    const segs = [["flight", "In flight"], ["parked", "Parked"], ["ready", "Ready"], ["done", "Done today"]];
    const list = d.tickets.filter(t => t.group === state.tseg);
    return `<div class="seg" role="group" aria-label="Ticket state">${segs.map(([k, l]) =>
      `<button type="button" data-seg="${k}" aria-pressed="${state.tseg === k}">${l}<span class="n">${d.tickets.filter(t => t.group === k).length}</span></button>`).join("")}</div>
      <div class="list">${list.length ? list.map(t => `
        <button class="row" type="button" data-open="t" data-id="${esc(t.id)}">
          <div class="l1"><span class="id">${esc(t.id)}</span><span class="title">${esc(t.title)}</span></div>
          <div class="l1"><span class="tag plain">${esc(t.repo)}</span><span class="pos ${TONE[t.tone] || ""}">${esc(t.position)}</span></div>
        </button>`).join("") : `<div class="empty">None.</div>`}</div>`;
  },
  roles(d) {
    return `<div class="list" style="margin-top:8px">${d.roles.map(r => `
      <button class="row" type="button" data-open="r" data-id="${esc(r.name)}">
        <div class="l1"><span class="title">${esc(r.name)}</span><span class="meta">set ${hm(r.since)}</span></div>
        <div class="pos">${esc(r.doing || "no status set")}</div>
      </button>`).join("")}</div>
      <p class="note" style="margin:10px 4px">Each role sets its own line. Roles wake on events: a note from you, a park, a new ticket, a question answered.</p>`;
  },
  activity(d) {
    const chips = [["all", "All"], ["merges", "Merges"], ["parks", "Parks"], ["decisions", "Decisions"], ["posts", "Posts"]];
    const want = { merges: a => a.kind === "merge", parks: a => a.kind === "park", decisions: a => a.kind === "decision", posts: a => a.source !== "yardd" }[state.afilter] || (() => true);
    const label = { merge: ["merge", "green"], park: ["park", "amber"], ci: ["CI", "plain"], button: ["button", "plain"], decision: ["decision", "green"], alert: ["alert", "red"], report: ["report", "plain"] };
    const list = d.items.filter(want);
    return `<div class="seg" role="group" aria-label="Filter">${chips.map(([k, l]) =>
      `<button type="button" data-filter="${k}" aria-pressed="${state.afilter === k}">${l}</button>`).join("")}</div>
      <div class="list">${list.length ? list.map(a => {
        const [lt, tone] = label[a.kind] || [a.kind, "plain"];
        const did = a.post && a.post.decision && a.post.decision.id;
        const head = `<div class="l1"><span class="meta" style="min-width:42px">${hm(a.at)}</span><span class="src" title="${a.source === "yardd" ? "recorded by yardd" : "posted by " + esc(a.source)}">${esc(a.source)}</span><span class="tag ${tone}">${esc(lt)}</span>${did ? `<span class="id">${esc(did)}</span>` : ""}</div>`;
        if (a.post) return `<button class="row" type="button" data-open="r" data-id="${esc(a.source)}">${head}${postHtml(a.post)}</button>`;
        const inner = head + `<div class="pos">${esc(a.text)}</div>`;
        return a.ticket ? `<button class="row" type="button" data-open="t" data-id="${esc(a.ticket)}">${inner}</button>` : `<div class="row">${inner}</div>`;
      }).join("") : `<div class="empty">Nothing yet today.</div>`}</div>
      <p class="note" style="margin:10px 4px">yardd: events the service records itself. A role's name: a post that role made on purpose.</p>`;
  },
  system(d) {
    const slots = (n, busy) => `<div class="slots" aria-hidden="true">${Array.from({ length: n }, (_, i) => `<i class="${i < busy ? "busy" : ""}"></i>`).join("")}</div>`;
    const on = d.launching.on;
    const mainTag = { green: "green", red: "red", running: "amber" };
    return `<h2 class="sec">Hosts and lanes</h2><div class="list">${d.hosts.map(h => `
      <div class="row"><div class="l1"><span class="title">${esc(h.name)}</span><span class="meta">${h.lanes_busy} of ${h.lanes} lanes busy · ${h.builds_busy} of ${h.builds} build slots busy</span></div>
      <div class="meta" style="margin-top:6px">Lanes</div>${slots(h.lanes, h.lanes_busy)}
      <div class="meta" style="margin-top:6px">Build slots</div>${slots(h.builds, h.builds_busy)}</div>`).join("")}</div>
      <h2 class="sec">Launching and main</h2><div class="list">
        <div class="row"><div class="l1"><span class="title">Launching</span>${on ? '<span class="tag green">on</span>' : `<span class="tag amber">paused${d.launching.paused_by === "owner" ? " by you" : ""}</span>`}</div></div>
        ${d.mains.map(m => `<div class="row"><div class="l1"><span class="title">Main: ${esc(m.repo)}</span><span class="tag ${mainTag[m.state] || "plain"}">${esc(m.state)}</span></div>${m.note ? `<div class="meta">${esc(m.note)}</div>` : ""}</div>`).join("")}
      </div>
      <h2 class="sec">Quota left</h2><div class="list">${d.quota.length ? d.quota.map(q => `
        <div class="row"><div class="l1"><span class="title">${esc(q.name)}</span><span>${Number(q.left)}% left</span></div>
        <div class="meter ${q.left < 35 ? "low" : ""}" role="img" aria-label="${esc(q.name)}: ${Number(q.left)} percent left"><span style="width:${Math.max(0, Math.min(100, Number(q.left)))}%"></span></div>
        <div class="meta">${esc(q.reset)}</div></div>`).join("") : `<div class="row meta">Not known.</div>`}</div>
      <h2 class="sec">Store</h2><div class="list"><div class="row"><div class="l1"><span class="title">Last backup</span><span>${d.backup.last_at ? `${hm(d.backup.last_at)} to ${esc(d.backup.target)}` : "none yet"}</span></div>
        <div class="meta">${d.backup.nightly_at ? `Nightly push ${hm(d.backup.nightly_at)}, ${d.backup.nightly_ok ? "done" : "failed"}` : "No nightly push yet"}</div></div></div>
      <h2 class="sec">Actions</h2>
      ${[["pause", "Pause launching"], ["resume", "Resume launching"], ["restart-role", "Restart a role"], ["restart-workers", "Restart yardd's workers"], ["stop-lane", "Stop a lane"]].map(([k, l]) =>
        `<button type="button" class="btn ${k === "stop-lane" || k === "restart-workers" ? "danger" : ""}" data-action="${k}" ${(k === "pause" && !on) || (k === "resume" && on) ? "disabled" : ""}>${l}</button>`).join("")}
      <p class="note" style="margin:10px 4px">SSH to the box stays the fallback when yardd is down.</p>`;
  }
};

/* ---------- detail views ---------- */
function openDetail(kind, id) {
  if (kind === "q" && !findQuestion(id)) { toast("Already answered"); return; }
  if (!state.detail) lastFocus = document.activeElement;
  state.detail = { kind, id };
  renderDetail(true);
  $("#detail").hidden = false; $("#detail").scrollTop = 0;
  document.body.style.overflow = "hidden";
  $("#detail [data-back]").focus();
  refresh();
}
function closeDetail() {
  state.detail = null;
  $("#detail").hidden = true; document.body.style.overflow = "";
  render();
  if (lastFocus && document.contains(lastFocus)) lastFocus.focus();
}
const findQuestion = id => data["needs-you"] && data["needs-you"].questions.find(q => String(q.id) === String(id));
function detailLabel() {
  const d = state.detail;
  if (d.kind === "q") { const q = findQuestion(d.id); return q ? `Question from ${q.from}` : "Question"; }
  return d.id;
}
/* full: rebuild the header too. A poll never redraws over text the owner is typing. */
function renderDetail(full) {
  const d = state.detail;
  if (!d) return;
  const typing = [...document.querySelectorAll("#detail textarea")].some(t => t.value || t === document.activeElement);
  if (!full && typing) return;
  const label = detailLabel();
  const name = detailSource();
  let body;
  if (d.kind === "q") { const q = findQuestion(d.id); body = q ? questionView(q) : `<div class="empty">This question is answered.</div>`; }
  else body = data[name] ? (d.kind === "t" ? ticketView(data[name]) : roleView(data[name])) : failed(name);
  if (full) {
    $("#detail-body").innerHTML = `<header class="top"><button class="back" type="button" data-back aria-label="Back"><svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" aria-hidden="true"><path d="M15 5l-7 7 7 7"/></svg>Back</button><h1 style="font-size:17px" id="detail-title"></h1></header><div class="screen"></div>`;
  }
  $("#detail-title").textContent = label;
  $("#detail").setAttribute("aria-label", label);
  $("#detail .screen").innerHTML = body;
}

function questionView(q) {
  return `<div class="l1"><span class="tag ${roleTag(q)}">${esc(q.from)}</span><span class="meta">asked ${hm(q.at)}${q.ticket ? ` · ${esc(q.ticket)}, ${esc(q.topic)}` : ""}</span></div>
    <div class="qtitle">${esc(q.title)}</div>
    <div class="card"><h3>Context</h3><ul>${q.context.map(c => `<li>${esc(c)}</li>`).join("")}</ul>
      ${q.ticket ? `<button class="btn" type="button" data-open="t" data-id="${esc(q.ticket)}">Open ${esc(q.ticket)}</button>` : ""}</div>
    <h2 class="sec">Options</h2>
    ${q.options.map(o => `<div class="opt ${o.recommended ? "rec" : ""}">
      <h4>${esc(o.key)}. ${esc(o.label)} ${o.recommended ? `<span class="tag">${esc(q.from)} recommends</span>` : ""}</h4>
      <div class="meta">For</div><ul>${o.for.map(x => `<li>${esc(x)}</li>`).join("")}</ul>
      <div class="meta">Against</div><ul>${o.against.map(x => `<li>${esc(x)}</li>`).join("")}</ul></div>`).join("")}
    <div class="card"><h3>Recommendation</h3><p>${esc(q.recommendation)}</p></div>
    <h2 class="sec">Answer</h2>
    ${q.options.map(o => `<button type="button" class="btn ${o.recommended ? "primary" : ""}" data-answer="${esc(q.id)}" data-key="${esc(o.key)}">${esc(o.key)}. ${esc(o.label)}</button>`).join("")}
    <label class="lab" for="reply-text">Reply in words</label>
    <textarea id="reply-text" placeholder="Ask a follow-up or give a different answer"></textarea>
    <button type="button" class="btn" data-answer="${esc(q.id)}" data-key="">Send reply</button>
    <p class="note">Your answer is recorded as an owner answer on the board and wakes ${esc(q.from)}.</p>`;
}

function ticketView(t) {
  let h = `<div class="l1"><span class="id">${esc(t.id)}</span><span class="tag plain">${esc(t.repo)}</span>${t.host ? `<span class="meta">on the ${esc(t.host)}</span>` : ""}</div>
    <div class="qtitle">${esc(t.title)}</div><div class="pos ${TONE[t.tone] || ""}">${esc(t.position)}</div>`;
  if (t.group === "ready") h += `<div class="card"><h3>Position</h3><p>On the ready list. Nothing blocks it.${t.note ? " " + esc(t.note) : ""}</p></div>`;
  if (t.park) h += `<div class="card" style="border-color:var(--red)"><h3>Parked</h3><dl class="kv">
      <dt>Reason</dt><dd>${esc(t.park.reason)}</dd><dt>Seen</dt><dd>${esc(t.park.seen)}</dd><dt>Who has it</dt><dd>${esc(t.park.who || "not known")}</dd></dl>
      ${t.question != null ? `<button class="btn primary" type="button" data-open="q" data-id="${esc(t.question)}">Answer the question</button>` : ""}</div>`;
  if (t.done_when.length) h += `<div class="card"><h3>Done when</h3><ul>${t.done_when.map(x => `<li>${esc(x)}</li>`).join("")}</ul></div>`;
  if (t.steps.length) h += `<div class="card"><h3>Steps</h3><ol class="tl">${t.steps.map(s => `<li class="${s.state === "done" ? "" : esc(s.state)}"><span class="t">${hm(s.at)}</span><span class="dot" aria-hidden="true"></span><span class="what">${esc(s.text)}${s.state === "now" ? ' <span class="sr">(current)</span>' : ""}</span></li>`).join("")}</ol></div>`;
  const links = [];
  if (httpsOnly(t.pr_url)) links.push(`<a href="${esc(t.pr_url)}" target="_blank" rel="noopener noreferrer" data-ext="PR #${esc(t.pr)}">PR #${esc(t.pr)}</a>`);
  if (httpsOnly(t.issue_url)) links.push(`<a href="${esc(t.issue_url)}" target="_blank" rel="noopener noreferrer" data-ext="issue #${esc(t.issue)}">Issue #${esc(t.issue)}</a>`);
  if (links.length) h += `<div class="card"><h3>Links</h3><div class="linkrow">${links.join("")}</div></div>`;
  if (t.review) h += `<div class="card"><h3>Review</h3><p>${esc(t.review)}</p></div>`;
  const who = d => d.kind === "owner" ? "owner answer" : `${esc(d.decided_by || d.kind)} decided${d.ratified_by ? `, ${esc(d.ratified_by)} ratified` : d.kind === "team" ? ", not yet ratified" : ""}`;
  h += `<div class="card"><h3>Decisions</h3>${t.decisions.length
    ? t.decisions.map(d => `<p><span class="id">${esc(d.id)}</span> ${esc(d.text)}<br><span class="meta">${who(d)}</span></p>`).join("")
    : `<p class="meta">None recorded.</p>`}</div>`;
  if (t.group === "flight" || t.group === "parked") h += `<button type="button" class="btn danger" data-action="stop-lane" data-lane="${esc(t.id)}">Stop this lane</button>`;
  return h;
}

function roleView(r) {
  return `<h2 class="sec" style="margin-top:8px">Doing</h2>
    <div class="card" style="margin-top:0"><div class="doing">${esc(r.doing || "no status set")}</div><div class="meta">${r.since ? `since ${hm(r.since)}, set by ${esc(r.name)}` : ""}</div></div>
    <h2 class="sec">Waiting on</h2>
    <div class="list">${r.waiting.length ? r.waiting.map(w => `<div class="row" style="min-height:44px">${esc(w)}</div>`).join("") : `<div class="row meta">Nothing.</div>`}</div>
    <h2 class="sec">Open questions to you</h2>
    <div class="list">${r.questions.length ? r.questions.map(q => `<button class="row" type="button" data-open="q" data-id="${esc(q.id)}">
        <div class="l1"><span class="id">${qid(q.id)}</span><span class="meta" style="margin-left:auto">${hm(q.at)}</span></div>
        <div class="title" style="margin-top:4px">${esc(q.title)}</div></button>`).join("") : `<div class="row meta">None open.</div>`}</div>
    <h2 class="sec">Posted today, newest first</h2>
    <div class="list">${r.posts.length ? r.posts.map(p => `<div class="row"><div class="l1"><span class="meta" style="min-width:42px">${hm(p.at)}</span><span class="tag ${tagFor(p.kind)}">${esc(p.kind)}</span>${p.decision && p.decision.id ? `<span class="id">${esc(p.decision.id)}</span>` : ""}</div>${postHtml(p)}</div>`).join("") : `<div class="row meta">Nothing yet.</div>`}</div>
    ${r.notes.length ? `<h2 class="sec">Your notes</h2>
    <div class="list">${r.notes.map(n => `<div class="row"><div class="l1"><span class="meta" style="min-width:42px">${hm(n.at)}</span>${noteState(n)}</div><div class="pos">${esc(n.text)}</div></div>`).join("")}</div>` : ""}
    <button type="button" class="btn primary" style="margin-top:16px" data-note="${esc(r.name)}">Leave a note</button>`;
}

/* ---------- confirm sheet ---------- */
const PASSKEY = `<div class="pk">Passkey required</div><p class="note">The passkey step comes in a later slice; this one sends without it. The press is recorded on the board with the time and your name as owner.</p>`;
function openSheet(html, onConfirm, confirmLabel, plain, check) {
  const s = $("#sheet");
  $("#sheet-body").innerHTML = html + (plain ? "" : PASSKEY) + `
    <div class="acts"><button type="button" class="btn" data-sheet="cancel">Cancel</button><button type="button" class="btn primary" data-sheet="ok">${esc(confirmLabel)}</button></div>`;
  s._ok = onConfirm; s._check = check || null;
  s.showModal();
}
const picker = items => `<fieldset class="pick" style="border:0;padding:0;margin:8px 0 0"><legend class="meta">Pick one</legend>${items.map(([v, meta, on], i) =>
  `<label><input type="radio" name="pick" value="${esc(v)}" ${on || (i === 0 && !items.some(x => x[2])) ? "checked" : ""}>${esc(v)} <span class="meta">${esc(meta)}</span></label>`).join("")}</fieldset>`;
async function sheetForAction(k, lane) {
  const need = { "restart-role": "roles", "stop-lane": "tickets" }[k];
  if (need && !data[need]) await load(need);
  if (need && !data[need]) { toast(`Could not load ${need}`); return; }
  const H = {
    pause: ["Pause launching", `<p>No new lanes start on any host. Lanes running now carry on to merge or park.</p>`],
    resume: ["Resume launching", `<p>Lanes start again from the ready list up to each host's cap.</p>`],
    "restart-role": ["Restart a role", `<p>The role's process stops and starts again. It rereads its status, its posts and your notes; nothing on the board is lost. Lanes keep running.</p>`
      + (need === "roles" ? picker(data.roles.roles.map(r => [r.name, r.doing || ""])) : "")],
    "restart-workers": ["Restart yardd's workers", `<p>The worker processes on each lane host restart. Running builds and checks are stopped and rerun from their last step; lanes resume from the event log. The store is not touched.</p>`],
    "stop-lane": ["Stop a lane", `<p>The lane's current job is cancelled and the ticket is parked with the reason "stopped by you". Its worktree and PR stay.</p>`
      + (need === "tickets" ? picker(data.tickets.tickets.filter(t => t.group === "flight" || t.group === "parked").map(t => [t.id, t.position, t.id === lane])) : "")]
  }[k];
  if (!H) return;
  openSheet(`<h3 id="sheet-title">${H[0]}</h3>${H[1]}`, v => {
    const body = k === "restart-role" ? { role: v } : k === "stop-lane" ? { ticket: v } : {};
    return send(`actions/${k}`, body, `${H[0]}${v ? " " + v : ""}: recorded on the board`);
  }, "Confirm");
}

/* ---------- events ---------- */
document.addEventListener("click", async e => {
  const b = e.target.closest("button, a");
  if (!b) return;
  const d = b.dataset;
  if (d.tab) { state.tab = d.tab; if (state.detail) closeDetail(); render(); window.scrollTo(0, 0); refresh(); return; }
  if (d.seg) { state.tseg = d.seg; render(); return; }
  if (d.filter) { state.afilter = d.filter; render(); return; }
  if (d.back !== undefined) { closeDetail(); refresh(); return; }
  if (d.ext && FIXTURES) { e.preventDefault(); toast(`Opens ${d.ext} on GitHub`); return; }
  if (d.open) { openDetail(d.open, d.id); return; }
  if (d.action) { sheetForAction(d.action, d.lane); return; }
  if (d.answer !== undefined) {
    const q = findQuestion(d.answer);
    if (!q) { toast("Already answered"); return; }
    let text, body;
    if (!d.key) {
      text = $("#reply-text").value.trim();
      if (!text) { $("#reply-text").focus(); toast("Write a reply first"); return; }
      body = { text };
    } else { text = `${d.key}. ${q.options.find(o => o.key === d.key).label}`; body = { option: d.key }; }
    openSheet(`<h3 id="sheet-title">Send your answer to ${esc(q.from)}</h3><p class="meta">${esc(q.title)}</p><p><strong>Your answer:</strong> ${esc(text)}</p>
      <p>${q.ticket ? `${esc(q.ticket)} relaunches when ${esc(q.from)} records it.` : `${esc(q.from)} acts on it and posts a report when done.`}</p>`,
      async () => {
        const sent = await send(`questions/${q.id}/answer`, body, "Answer recorded on the board");
        if (sent) { $("#sheet").close(); closeDetail(); }
        return sent;
      }, "Send");
    return;
  }
  if (d.note) {
    const name = d.note;
    openSheet(`<h3 id="sheet-title">Leave a note for ${esc(name)}</h3>
      <label class="lab" for="note-text" style="margin-top:4px">Note</label>
      <textarea id="note-text" placeholder="What should ${esc(name)} look at?"></textarea>
      <p class="note">Wakes the role. It answers by posting or by changing its status, not by replying here.</p>`,
      () => send(`roles/${name}/notes`, { text: $("#note-text").value.trim() }, `Note delivered to ${name}`), "Send note", true,
      () => { const ta = $("#note-text"); if (ta.value.trim()) return true; ta.focus(); toast("Write a note first"); return false; });
    return;
  }
  if (d.sheet) {
    const s = $("#sheet");
    if (d.sheet === "ok") {
      if (s._check && !s._check()) return;
      const pick = s.querySelector('input[name="pick"]:checked');
      if (s._busy) return;
      s._busy = true; b.disabled = true;
      // The sheet, and the note typed in it, stay until the write is accepted.
      let sent;
      try { sent = await s._ok(pick && pick.value); } finally { s._busy = false; b.disabled = false; }
      if (sent !== false || FIXTURES) s.close();
    } else s.close();
  }
});
document.addEventListener("keydown", e => {
  if (e.key === "Escape" && state.detail && !$("#sheet").open) closeDetail();
});

render();
renderFoot();
refresh();
