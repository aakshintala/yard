"use strict";
/* Yard console. Reads the API described in docs/design/console-api.md.
   ?fixtures=1 reads fixtures/<name>.json instead and sends nothing. */

const FIXTURES = new URLSearchParams(location.search).get("fixtures") === "1";
const POLL_MS = 10000;
const FETCH_MS = 8000; // a request that has not finished by then fails, so a stalled one cannot hold the poll
const state = { tab: "needs", tseg: "flight", afilter: "all", detail: null, src: null, seek: false };
const data = {};   // endpoint name -> parsed JSON
const raw = {};    // endpoint name -> response text, to skip redraws when nothing changed
const errors = {}; // endpoint name -> message of the last failed load
let updatedAt = null;
let lastFocus = null;

/* ---------- loading ---------- */
const PAGE = 20; // closed topics per page, as yardd pages them
const source = name => !FIXTURES ? `api/${name}` : name.startsWith("topics?") ? "fixtures/topics.json" : name === "activity?all=1" ? "fixtures/activity-all.json" : `fixtures/${name}.json`;
/* Fixtures mode: fixtures/topics.json holds every topic, so the app applies a list query itself, as yardd would. */
function fixtureTopics(name, text) {
  const q = new URLSearchParams(name.split("?")[1]);
  const st = q.get("state") || "open", role = q.get("role"), ticket = q.get("ticket"), before = q.get("before");
  let ts = JSON.parse(text).topics.filter(t => t.state === st && (!role || t.from === role || t.to === role) && (!ticket || t.ticket === ticket));
  if (st === "open") return JSON.stringify({ topics: ts.sort((a, b) => a.last_at - b.last_at), next_before: null });
  // yardd pages by the closing post's id. Real summaries do not carry it; fixtures/topics.json adds it as closed_post.
  ts = ts.sort((a, b) => b.closed_post - a.closed_post).filter(t => !before || t.closed_post < Number(before));
  const page = ts.slice(0, PAGE);
  return JSON.stringify({ topics: page, next_before: ts.length > PAGE ? page[PAGE - 1].closed_post : null });
}
const getJSON = url => fetch(url, { cache: "no-store", headers: { Accept: "application/json" }, signal: AbortSignal.timeout(FETCH_MS) });
async function load(name) {
  try {
    const r = await getJSON(source(name));
    if (!r.ok) throw new Error(`HTTP ${r.status}`);
    let text = await r.text();
    if (FIXTURES && name.startsWith("topics?")) text = fixtureTopics(name, text);
    const parsed = JSON.parse(text);
    delete errors[name];
    if (raw[name] === text) return false;
    raw[name] = text; data[name] = parsed;
    return true;
  } catch (e) {
    // A second failure with the same message changes nothing on screen: no redraw, so a poll against a down yardd leaves focus alone.
    const same = errors[name] === e.message;
    errors[name] = e.message;
    return !same;
  }
}
const TAB_SOURCE = { needs: "needs-you", tickets: "tickets", roles: "roles", activity: "activity", system: "system" };
/* The CI filter shows rows `GET /api/activity` leaves out, so it reads `?all=1`. */
const tabSource = () => state.tab === "activity" && state.afilter === "ci" ? "activity?all=1" : TAB_SOURCE[state.tab];
/* The endpoints behind the open detail view; the first is its main one. */
function detailSources() {
  const d = state.detail;
  if (!d) return [];
  const id = encodeURIComponent(d.id);
  if (d.kind === "t") return [`tickets/${id}`, `topics?state=open&ticket=${id}`, `topics?state=closed&ticket=${id}`];
  if (d.kind === "r") return [`roles/${id}`, `topics?state=open&role=${id}`];
  if (d.kind === "topic") return [`topics/${id}`];
  return ["topics?state=closed"];
}
/* Polls what is on screen, plus needs-you for the tab badge. */
let loading = false, again = false;
async function refresh() {
  if (loading) { again = true; return; }   // what is on screen may have changed: run once more when this pass ends
  loading = true;
  try {
    do {
      again = false;
      const names = new Set(["needs-you", tabSource()]);
      detailSources().forEach(n => names.add(n));
      const changed = await Promise.all([...names].map(load));
      for (const n of Object.keys(errors)) if (!names.has(n)) delete errors[n];   // an endpoint no longer on screen is not polled, so its error would never clear
      if (await syncOlder()) changed.push(true);
      if (![...names].some(n => errors[n])) updatedAt = Date.now();
      if (changed.some(Boolean)) { render(); renderDetail(false); }
      renderFoot();
    } while (again);
  } finally { loading = false; }
}
/* Every 10 s; every 5 s while a topic is open, so a role's reply shows without a reload. */
let tick = 0;
setInterval(() => {
  tick++;
  if (document.hidden || $("#sheet").open) return;
  if (tick % 2 === 0 || (state.detail && state.detail.kind === "topic")) refresh();
}, POLL_MS / 2);
document.addEventListener("visibilitychange", () => { if (!document.hidden) refresh(); });

/* ---------- writes ---------- */
/* Writes come in two tiers (identities.md section 4). A reply, a close, a note and an answer to a question without
   keep_list go out on the session cookie alone. A keep-list answer and every action button are one-use: yardd issues a
   challenge for the method, path and body to this session, and runs the write once. Its answer says whether it wants
   the passkey ("assertion": true, with [console] signed_writes on): then the device signs the challenge and the write
   carries the assertion; else the write carries the challenge's id. The page keeps no copy of the setting.
   A write refused with sign_in signs in with the passkey, which sets the session cookie, and is sent once more. A 409
   confirm lists why the action needs the owner's word; once given, it is sent again with "confirm": true. */
const why = (j, r) => j.detail || j.error || "HTTP " + r.status;
async function postJSON(path, body) {
  const r = await fetch(new URL(path, location.href), { method: "POST", headers: { "Content-Type": "application/json", Accept: "application/json" }, body: JSON.stringify(body) });
  return [r, await r.json().catch(() => ({}))];
}
async function passkey(publicKey) {
  if (typeof PublicKeyCredential === "undefined" || !PublicKeyCredential.parseRequestOptionsFromJSON) throw new Error("this browser has no passkeys here: open the console over https");
  return (await navigator.credentials.get({ publicKey: PublicKeyCredential.parseRequestOptionsFromJSON(publicKey) })).toJSON();
}
async function signIn() {
  let [r, j] = await postJSON("auth/login/options", {});
  if (!r.ok) throw new Error(why(j, r));
  [r, j] = await postJSON("auth/login", { credential: await passkey(j.publicKey) });
  if (!r.ok) throw new Error(why(j, r));
}
const needsSignIn = (r, j) => r.status === 401 && j.error === "sign_in";
/* The header that makes one write one-use, or null when this browser has no live session. */
async function oneUse(path, body) {
  const [r, j] = await postJSON("auth/challenge", { method: "POST", path, body });
  if (needsSignIn(r, j)) return null;
  if (!r.ok) throw new Error(why(j, r));
  if (j.assertion !== true) return { "X-Yard-Challenge": j.id };
  return { "X-Yard-Assertion": btoa(JSON.stringify(await passkey(j.publicKey))) };
}
/* Resolves to yardd's reply when it accepted the write, else false. */
async function send(path, body, done, signed) {
  if (FIXTURES) { toast("fixtures: nothing was sent"); return false; }
  try {
    const url = new URL(`api/${path}`, location.href);
    let text = JSON.stringify(body);
    for (let tried = false; ; tried = true) {
      const headers = { "Content-Type": "application/json", Accept: "application/json" };
      if (signed) {
        const h = await oneUse(url.pathname + url.search, text);
        if (h === null && !tried) { await signIn(); continue; }
        if (h === null) throw new Error("not signed in");
        Object.assign(headers, h);
      }
      const r = await fetch(url, { method: "POST", headers, body: text });
      const j = await r.json().catch(() => ({}));
      if (needsSignIn(r, j) && !tried) { await signIn(); continue; }
      if (r.status === 409 && j.error === "confirm" && !body.confirm) {
        if (!confirm([].concat(j.detail || []).join("\n") + "\n\nGo ahead anyway?")) { toast("Not sent"); return false; }
        body = { ...body, confirm: true };
        text = JSON.stringify(body);
        continue;
      }
      if (!r.ok || !j.ok) { toast(`Not sent: ${why(j, r)}`); return false; }
      toast(j.text || done);
      refresh();
      return j;
    }
  } catch (e) { toast(`Not sent: ${e.message}`); return false; }
}

/* ---------- helpers ---------- */
const $ = s => document.querySelector(s);
const esc = s => String(s == null ? "" : s).replace(/[&<>"']/g, c => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
const hm = ms => ms == null ? "" : new Date(ms).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", hour12: false });
const tid = t => `${t.kind === "note" ? "N" : "Q"}-${t.id}`;
/* Drafts: a half-written reply survives a reload. Kept on every input event, cleared when yardd accepts the write. */
const DRAFT = k => `yard.draft.${k}`;
const draft = {
  get: k => { try { return localStorage.getItem(DRAFT(k)) || ""; } catch { return ""; } },
  set: (k, v) => { try { v ? localStorage.setItem(DRAFT(k), v) : localStorage.removeItem(DRAFT(k)); } catch { /* storage off: no draft */ } }
};
document.addEventListener("input", e => { const k = e.target.dataset && e.target.dataset.draft; if (k) draft.set(k, e.target.value); });
const TONE = { normal: "", warn: "amber", bad: "red", good: "green" };
const tagFor = k => ({ decision: "green", alert: "red", report: "plain" }[k] || "plain");
const roleTag = t => t.keep_list ? "red" : t.kind === "note" ? "plain" : "amber";
function owesTag(t) {
  if (t.state === "closed") return `<span class="tag green">closed</span>`;
  return t.owes === "owner" ? `<span class="tag amber">you owe a reply</span>` : `<span class="tag plain">${esc(t.owes)} owes a reply</span>`;
}
/* One topic summary as a row. */
function topicRow(t) {
  const who = t.from === "owner" ? `you → ${esc(t.to)}` : esc(t.from);
  return `<button class="row" type="button" data-open="topic" data-id="${esc(t.id)}">
    <div class="l1"><span class="tag ${roleTag(t)}">${who}</span><span class="id">${tid(t)}</span>
      <span class="meta">${t.ticket ? `${esc(t.ticket)} · ${esc(t.label)}` : esc(t.label)}</span><span class="meta" style="margin-left:auto">${hm(t.state === "closed" ? t.closed_at : t.last_at)}</span></div>
    <div class="title" style="margin-top:4px">${esc(t.title)}</div>
    <div class="l1" style="margin-top:2px">${owesTag(t)}${t.replies ? `<span class="meta last">${t.replies} more · ${esc(t.last)}</span>` : ""}</div>
    ${t.keep_list && t.state === "open" ? '<div class="meta">Keep list: needs your approval</div>' : ""}
  </button>`;
}
const topicList = (ts, none) => `<div class="list">${ts.length ? ts.map(topicRow).join("") : `<div class="row meta">${none}</div>`}</div>`;
const httpsOnly = u => typeof u === "string" && u.startsWith("https://") ? u : null;
const failed = name => `<div class="list"><div class="empty">${errors[name] ? `Could not load: ${esc(errors[name])}` : "Loading…"}</div></div>`;

function toast(msg) {
  const t = $("#toast"); t.textContent = ""; t.textContent = msg;   // always rendered: a region that appears with its text is not announced
  clearTimeout(toast.h); toast.h = setTimeout(() => { t.textContent = ""; }, 2600);
}
let footErr = false;
function renderFoot() {
  const f = $("#foot");
  const errs = Object.entries(errors);
  if (errs.length > 0 !== footErr) { footErr = errs.length > 0; toast(footErr ? "Could not reach yardd" : "yardd is back"); }   // the footer is not a live region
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

/* ---------- tabs ---------- */
const ICONS = {
  needs: '<path d="M12 3a6 6 0 0 0-6 6v4l-2 3h16l-2-3V9a6 6 0 0 0-6-6z"/><path d="M10 19a2 2 0 0 0 4 0"/>',
  tickets: '<rect x="4" y="4" width="16" height="16" rx="2"/><path d="M8 9h8M8 13h8M8 17h5"/>',
  roles: '<circle cx="8" cy="9" r="3"/><circle cx="16" cy="9" r="3"/><path d="M3 19c0-3 2-5 5-5s5 2 5 5M13 19c0-3 1.5-5 4-5s4 2 4 5"/>',
  activity: '<path d="M3 12h4l3-7 4 14 3-7h4"/>',
  system: '<rect x="4" y="4" width="16" height="6" rx="1.5"/><rect x="4" y="14" width="16" height="6" rx="1.5"/><path d="M8 7h.01M8 17h.01"/>'
};
const TABS = [["needs", "Needs you"], ["tickets", "Tickets"], ["roles", "Roles"], ["activity", "Activity"], ["system", "System"]];
const openCount = () => data["needs-you"] ? data["needs-you"].topics.length : 0;

function renderTabs() {
  const n = openCount();
  $("#tabbar").innerHTML = TABS.map(([k, label]) => `<button type="button" data-tab="${k}" ${state.tab === k ? 'aria-current="page"' : ""}>
      <svg viewBox="0 0 24 24" aria-hidden="true">${ICONS[k]}</svg>${label}
      ${k === "needs" && n ? `<span class="badge" aria-label="${n} open">${n}</span>` : ""}</button>`).join("");
}
function subtitle() {
  const d = data[tabSource()];
  if (!d) return "";
  switch (state.tab) {
    case "needs": return openCount() ? `${openCount()} open` : "";
    case "tickets": return [...new Set(d.tickets.map(t => t.repo))].join(", ");
    case "roles": return `${d.roles.length} roles`;
    case "activity": return "today";
    case "system": return d.launching.on ? "launching on" : "launching paused";
  }
}
/* A rewrite of #main destroys the node the browser anchors the scroll to. Note the first row on screen before it, and put it back after. */
const rowKey = r => `${r.dataset.id ?? ""}|${r.textContent}`;
const rowId = r => r.dataset.id === undefined ? null : `${r.dataset.open}|${r.dataset.id}|${r.dataset.src ?? ""}`;
const mainRows = () => [...document.querySelectorAll("#main .row")];
/* A row is found again by its text; failing that (the poll changed it), by its place among the rows of its item,
   when the poll left as many rows for that item as before. */
function anchorRow() {
  const below = $("header.top").getBoundingClientRect().bottom, rows = mainRows();
  const i = rows.findIndex(r => r.getBoundingClientRect().bottom > below);
  if (i < 0) return null;
  const key = rowKey(rows[i]), id = rowId(rows[i]), kin = id === null ? [] : rows.filter(r => rowId(r) === id);
  return {
    key, nth: rows.slice(0, i).filter(r => rowKey(r) === key).length, top: rows[i].getBoundingClientRect().top,
    id, idNth: kin.indexOf(rows[i]), idCount: kin.length
  };
}
function holdRow(box, a) {
  const rows = mainRows();
  let r = rows.filter(x => rowKey(x) === a.key)[a.nth];
  if (!r && a.id !== null) { const kin = rows.filter(x => rowId(x) === a.id); if (kin.length === a.idCount) r = kin[a.idNth]; }
  if (r) box.scrollTop += r.getBoundingClientRect().top - a.top;
}
/* Keyboard focus survives a rewrite: before one, the selector of the focused element when it sits in a region about to be rewritten; after, focus the match. */
function focusKey(regions) {
  const a = document.activeElement;
  if (!a || !a.dataset || !regions.some(r => r.contains(a))) return null;
  const q = v => String(v).replace(/["\\]/g, "\\$&");
  let sel = Object.entries(a.dataset).map(([k, v]) => k === "older" ? "[data-older]" : `[data-${k.replace(/[A-Z]/g, c => "-" + c.toLowerCase())}="${q(v)}"]`).join("");   // "Show older" carries the next cursor, which changes
  const href = a.getAttribute && a.getAttribute("href");
  if (href) sel += `[href="${q(href)}"]`;
  return sel || null;
}
function restoreFocus(sel, regions) {
  const n = sel && regions.map(r => r.querySelector(sel)).find(Boolean);
  if (n) n.focus({ preventScroll: true });
}
function render() {
  const regions = [$("#tabbar"), $("#main")], key = focusKey(regions);
  renderTabs();
  const title = TABS.find(t => t[0] === state.tab)[1];
  $("#screen-title").textContent = title;
  document.title = openCount() ? `(${openCount()}) Yard` : "Yard";
  $("#screen-sub").textContent = subtitle();
  const name = tabSource();
  const box = wide() ? $(".app") : document.scrollingElement, held = box && box.scrollTop > 0 ? anchorRow() : null;
  $("#main").innerHTML = data[name] ? SCREENS[state.tab](data[name]) : failed(name);
  if (held) holdRow(box, held);
  markSelected();
  restoreFocus(key, regions);
}

/* ---------- screens ---------- */
const SCREENS = {
  needs(d) {
    let h = `<h2 class="sec">Waiting on you, oldest first</h2>`;
    h += d.topics.length ? topicList(d.topics) : `<div class="list"><div class="empty">Nothing needs you.</div></div>`;
    const label = a => a.kind === "note" ? ["amber", "no reply"] : { open: ["amber", "open"], info: ["plain", "info"], clear: ["green", "clear"] }[a.state];
    h += `<h2 class="sec">Alerts</h2><div class="list">${d.alerts.length ? d.alerts.map(a => {
      const [tone, text] = label(a);
      const inner = `<div class="l1"><span class="meta">${hm(a.at)}</span><span class="tag ${tone}">${text}</span></div><div class="pos">${esc(a.text)}</div>`;
      if (a.topic != null) return `<button class="row" type="button" data-open="topic" data-id="${esc(a.topic)}" data-src="alert">${inner}</button>`;
      if (a.ticket) return `<button class="row" type="button" data-open="t" data-id="${esc(a.ticket)}" data-src="alert">${inner}</button>`;
      return `<div class="row">${inner}</div>`;
    }).join("") : `<div class="row meta">None.</div>`}</div>`;
    h += `<h2 class="sec">Archive</h2><div class="list"><button class="row" type="button" data-open="archive" data-id="closed"><div class="title">Closed topics</div><div class="meta">Every topic you took part in, newest first</div></button></div>`;
    return h;
  },
  tickets(d) {
    const segs = [["flight", "In flight"], ["parked", "Parked"], ["ready", "Ready"], ["done", "Done today"]];
    if (state.seek) {   // a ticket was opened by link: show the segment that holds its row
      const open = state.detail && d.tickets.find(t => t.id === state.detail.id);
      if (open) state.tseg = open.group;
      state.seek = false;
    }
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
    const chips = [["all", "All"], ["alerts", "Alerts"], ["merges", "Merges"], ["parks", "Parks"], ["main", "Main"], ["decisions", "Decisions"], ["posts", "Posts"], ["ci", "CI"]];
    const want = { alerts: a => a.kind === "alert", merges: a => a.kind === "merge", parks: a => a.kind === "park", main: a => a.kind === "main", decisions: a => a.kind === "decision", posts: a => a.source !== "yardd", ci: a => a.kind === "ci" }[state.afilter] || (() => true);
    const label = { merge: ["merge", "green"], park: ["park", "amber"], main: ["main", "plain"], ci: ["CI", "plain"], button: ["button", "plain"], decision: ["decision", "green"], alert: ["alert", "red"], report: ["report", "plain"] };
    const list = d.items.filter(want);
    return `<div class="seg" role="group" aria-label="Filter">${chips.map(([k, l]) =>
      `<button type="button" data-filter="${k}" aria-pressed="${state.afilter === k}">${l}</button>`).join("")}</div>
      <div class="list">${list.length ? list.map(a => {
        const [lt, tone] = label[a.kind] || [a.kind, "plain"];
        const did = a.post && a.post.decision && a.post.decision.id;
        const head = `<div class="l1"><span class="meta" style="min-width:42px">${hm(a.at)}</span><span class="src" title="${a.source === "yardd" ? "recorded by yardd" : "posted by " + esc(a.source)}">${esc(a.source)}</span><span class="tag ${tone}">${esc(lt)}</span>${did ? `<span class="id">${esc(did)}</span>` : ""}</div>`;
        if (a.post && a.source !== "yardd") return `<button class="row" type="button" data-open="r" data-id="${esc(a.source)}">${head}${postHtml(a.post)}</button>`;
        // yardd's own alert is no role: it opens its ticket.
        const inner = head + (a.post ? postHtml(a.post) : `<div class="pos">${esc(a.text)}</div>`);
        return a.ticket ? `<button class="row" type="button" data-open="t" data-id="${esc(a.ticket)}">${inner}</button>` : `<div class="row">${inner}</div>`;
      }).join("") : `<div class="empty">Nothing yet today.</div>`}</div>
      <p class="note" style="margin:10px 4px">yardd: events the service records itself. A role's name: a post that role made on purpose.</p>`;
  },
  system(d) {
    const slots = (n, busy) => `<div class="slots" aria-hidden="true">${Array.from({ length: n }, (_, i) => `<i class="${i < busy ? "busy" : ""}"></i>`).join("")}</div>`;
    const on = d.launching.on;
    const mainTag = { green: "green", red: "red", running: "amber" };
    /* Each section is a card in a grid from 900px, where System spans both panes; under 900px they stack as before. */
    return `<div class="system"><section><h2 class="sec">Hosts and lanes</h2><div class="list">${d.hosts.map(h => `
      <div class="row"><div class="l1"><span class="title">${esc(h.name)}</span><span class="meta">${h.lanes_busy} of ${h.lanes} lanes busy${h.lanes_held_parked ? ` · ${h.lanes_held_parked} held, taking no lane` : ""} · ${h.builds_busy} of ${h.builds} build slots busy</span></div>
      <div class="meta" style="margin-top:6px">Lanes</div>${slots(h.lanes, h.lanes_busy)}
      <div class="meta" style="margin-top:6px">Build slots</div>${slots(h.builds, h.builds_busy)}</div>`).join("")}</div></section>
      <section><h2 class="sec">Launching and main</h2><div class="list">
        <div class="row"><div class="l1"><span class="title">Launching</span>${on ? '<span class="tag green">on</span>' : `<span class="tag amber">paused${d.launching.paused_by === "owner" ? " by you" : ""}</span>`}</div></div>
        ${d.mains.map(m => `<div class="row"><div class="l1"><span class="title">Main: ${esc(m.repo)}</span><span class="tag ${mainTag[m.state] || "plain"}">${esc(m.state)}</span></div>${m.note ? `<div class="meta">${esc(m.note)}</div>` : ""}</div>`).join("")}
      </div></section>
      <section><h2 class="sec">Quota left</h2><div class="list">${d.quota.length ? d.quota.map(q => `
        <div class="row"><div class="l1"><span class="title">${esc(q.name)}</span><span>${Number(q.left)}% left</span></div>
        <div class="meter ${q.left < 35 ? "low" : ""}" role="img" aria-label="${esc(q.name)}: ${Number(q.left)} percent left"><span style="width:${Math.max(0, Math.min(100, Number(q.left)))}%"></span></div>
        <div class="meta">${esc(q.reset)}</div></div>`).join("") : `<div class="row meta">Not known.</div>`}</div></section>
      <section><h2 class="sec">Store</h2><div class="list"><div class="row"><div class="l1"><span class="title">Last backup</span><span>${d.backup.last_at ? `${hm(d.backup.last_at)} to ${esc(d.backup.target)}` : "none yet"}</span></div>
        <div class="meta">${d.backup.nightly_at ? `Nightly push ${hm(d.backup.nightly_at)}, ${d.backup.nightly_ok ? "done" : "failed"}` : "No nightly push yet"}</div></div></div></section>
      <section><h2 class="sec">Actions</h2>
      ${[["pause", "Pause launching"], ["resume", "Resume launching"], ["restart-role", "Restart a role"], ["restart-workers", "Restart yardd's workers"], ["stop-lane", "Stop a lane"]].map(([k, l]) =>
        `<button type="button" class="btn ${k === "stop-lane" || k === "restart-workers" ? "danger" : ""}" data-action="${k}" ${(k === "pause" && !on) || (k === "resume" && on) ? "disabled" : ""}>${l}</button>`).join("")}
      <p class="note" style="margin:10px 4px">SSH to the box stays the fallback when yardd is down.</p></section></div>`;
  }
};

/* ---------- routing and selection ----------
   The hash names the tab and the open item: #tickets, #needs/topic/12, #tickets/t/t-49.
   Every view change goes through it, so a reload or a pasted link restores the view and Back works. */
const KINDS = ["t", "r", "topic", "archive"];
const routeOf = (tab, d) => d ? `${tab}/${d.kind}/${encodeURIComponent(d.id)}` : tab;
function parseRoute(hash) {
  const [tab, kind, ...rest] = String(hash || "").replace(/^#\/?/, "").split("/");
  const id = rest.join("/");
  let detail = null;
  if (KINDS.includes(kind) && id) { try { detail = { kind, id: decodeURIComponent(id) }; } catch { /* a bad escape: no detail */ } }
  return { tab: TABS.some(t => t[0] === tab) ? tab : "needs", detail };
}
function navigate(tab, detail) {
  const h = routeOf(tab, detail);
  if (location.hash.replace(/^#/, "") === h) applyRoute(parseRoute(h)); else location.hash = h;
}
let pendingSrc;   // the row the owner clicked (null: one with no data-src), taken by the openDetail the click causes; undefined: no click
function applyRoute({ tab, detail }) {
  if (tab !== state.tab) { state.tab = tab; render(); window.scrollTo(0, 0); refresh(); }
  const d = state.detail;
  if (detail && (!d || d.kind !== detail.kind || d.id !== detail.id)) openDetail(detail.kind, detail.id);
  else if (!detail && d) { closeDetail(); refresh(); }
  if (pendingSrc !== undefined && state.detail) { state.src = pendingSrc; markSelected(); }   // the same item opened from another row
  pendingSrc = undefined;
}
window.addEventListener("hashchange", () => applyRoute(parseRoute(location.hash)));
/* Two panes from 900px: the list stays beside the open item. */
const wide = () => !!(window.matchMedia && window.matchMedia("(min-width: 900px)").matches);
const listRows = () => [...document.querySelectorAll("#main .row[data-open]")];
/* One row is marked: the one the owner clicked (its data-src), else the first row for the item. */
function markSelected() {
  const d = state.detail;
  let marked = false;
  listRows().forEach(b => {
    const on = !!d && !marked && b.dataset.open === d.kind && b.dataset.id === String(d.id) && (!state.src || b.dataset.src === state.src);
    if (on) marked = true;
    b.setAttribute("aria-current", on ? "true" : "false");
  });
}
/* The phone's detail covers the page, so the page must not scroll under it; at laptop width it does not. */
/* It also makes the covered list and tab bar inert: no Tab stop and no screen-reader reach under the detail. */
function syncLock() {
  const covered = !!state.detail && !wide();
  document.body.style.overflow = covered ? "hidden" : "";
  $(".app").inert = covered; $("nav.tabs").inert = covered;
}
window.addEventListener("resize", syncLock);
/* The row index after a j/k step from i of n rows; from no row, j goes to the first and k to the last. */
const step = (n, i, dir) => !n ? -1 : i < 0 ? (dir > 0 ? 0 : n - 1) : Math.max(0, Math.min(n - 1, i + dir));

/* ---------- detail views ---------- */
function openDetail(kind, id) {
  if (!state.detail) lastFocus = document.activeElement;
  state.detail = { kind, id };
  state.src = pendingSrc || null; pendingSrc = undefined;
  older.length = 0; older.next = undefined; older.start = undefined;
  renderDetail(true);
  $("#detail").hidden = false; $("#detail").scrollTop = 0;
  if (kind === "t" && state.tab === "tickets") { state.seek = true; if (data.tickets) render(); }   // render marks the row
  markSelected();
  syncLock();
  if (!wide()) $("#detail [data-back]").focus();
  refresh();
}
function closeDetail() {
  const was = state.detail;
  state.detail = null; state.src = null;
  $("#detail").hidden = true; syncLock();   // before render: an inert row cannot take focus back
  render();
  // The list was redrawn: put focus back on the row that was open, else where it was before.
  const row = listRows().find(b => b.dataset.open === was.kind && b.dataset.id === String(was.id));
  if (row) row.focus(); else if (lastFocus && document.contains(lastFocus)) lastFocus.focus();
}
/* Closed pages after the first, in the archive and on a ticket page, fetched by "Show older"; polling refreshes only the first. */
const older = [];
older.start = undefined;   // the cursor the first older page was fetched with
const olderButton = first => { const next = older.next === undefined ? first : older.next; return next != null ? `<button type="button" class="btn" data-older="${esc(next)}">Show older</button>` : ""; };
/* The closed-topics query behind the open archive or ticket page. */
const closedQuery = () => state.detail.kind === "t" ? `topics?state=closed&ticket=${encodeURIComponent(state.detail.id)}` : "topics?state=closed";
/* One page of closed topics older than `before`. */
async function closedPage(before) {
  const name = `${closedQuery()}&before=${encodeURIComponent(before)}`;
  const r = await getJSON(source(name));
  if (!r.ok) throw new Error(`HTTP ${r.status}`);
  const text = await r.text();
  return JSON.parse(FIXTURES ? fixtureTopics(name, text) : text);
}
const olderMark = () => `${older.length}|${older.start}|${older.next}`;   // changes when loadOlder or syncOlder changes the list
/* The next page of closed topics: true when it was added, else toasts why not. */
async function loadOlder(before) {
  const d = state.detail, was = olderMark();
  try {
    const j = await closedPage(before);
    if (state.detail !== d || olderMark() !== was) return false;   // the owner moved on, or a sync rebuilt the list, while it loaded
    if (!older.length) older.start = before;
    older.push(...j.topics); older.next = j.next_before;
    return true;
  } catch (e) { toast(`Could not load older topics: ${e.message}`); return false; }
}
/* When a topic closes, the first page's last topic drops off it and the older pages start below that topic.
   Fetch the pages again from the first page's new cursor, down to the oldest topic held. True when the list changed. */
async function syncOlder() {
  const d = state.detail, first = d && (d.kind === "t" || d.kind === "archive") ? data[closedQuery()] : null;
  if (!first || !older.length || String(first.next_before) === String(older.start)) return false;
  const was = olderMark();
  try {
    const held = older.next, got = [];
    let before = first.next_before, next = before;
    while (before != null) {
      const j = await closedPage(before);
      if (state.detail !== d || olderMark() !== was) return false;   // a "Show older" landed meanwhile: the next poll starts again
      got.push(...j.topics); next = before = j.next_before;
      if (held != null && before != null && Number(before) <= Number(held)) break;   // reached the oldest page held
    }
    const onFirst = new Set(first.topics.map(t => t.id));
    older.length = 0; older.push(...got.filter(t => !onFirst.has(t.id)));
    older.next = next; older.start = first.next_before;
    return true;
  } catch (e) {   // keep the list as it is; the footer says so, and the next poll tries again
    errors[closedQuery()] = e.message;
    return false;
  }
}
function detailLabel() {
  const d = state.detail, t = data[`topics/${d.id}`];
  if (d.kind === "topic") return t ? `${t.kind === "note" ? "Note to" : "Question from"} ${t.kind === "note" ? t.to : t.from}` : "Topic";
  if (d.kind === "archive") return "Closed topics";
  return d.id;
}
/* full: rebuild the header too. A poll never redraws over text the owner is typing:
   in a topic it redraws the posts and leaves the reply box alone. */
function renderDetail(full) {
  const d = state.detail;
  if (!d) return;
  const [name, ...more] = detailSources();
  const v = data[name];
  let flipped = false;   // the topic's state changed under the open view: redraw even over a focused reply box
  if (!full && d.kind === "topic" && v) {
    const shown = $("#detail .topic");
    if (shown && shown.dataset.state === v.state && $("#reply-text")) {
      $("#detail .tposts").innerHTML = postsHtml(v);
      $("#detail .tstate").innerHTML = owesTag(v);
      return;
    }
    flipped = !!shown && shown.dataset.state !== v.state;
  }
  const typing = [...document.querySelectorAll("#detail textarea")].some(t => t === document.activeElement);
  if (!full && typing && !flipped) return;
  const regions = [$("#detail-body")], key = focusKey(regions);
  const label = detailLabel();
  const body = !v ? failed(name) : d.kind === "t" ? ticketView(v, more.map(n => data[n])) : d.kind === "r" ? roleView(v, data[more[0]])
    : d.kind === "topic" ? topicView(v) : archiveView(v);
  if (full) {
    $("#detail-body").innerHTML = `<header class="top"><button class="back" type="button" data-back aria-label="Back"><svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" aria-hidden="true"><path d="M15 5l-7 7 7 7"/></svg>Back</button><h1 style="font-size:17px" id="detail-title"></h1></header><div class="screen"></div>`;
  }
  $("#detail-title").textContent = label;
  $("#detail").setAttribute("aria-label", label);
  $("#detail .screen").innerHTML = body;
  restoreFocus(key, regions);
}

const KIND_WORD = { question: "asked", note: "note", reply: "reply", answer: "answer", closed: "closed" };
function postsHtml(t) {
  return t.posts.map(p => `<div class="row post ${p.sender === "owner" ? "mine" : ""}"><div class="l1"><span class="meta" style="min-width:42px">${hm(p.at)}</span>
      <span class="src">${p.sender === "owner" ? "you" : esc(p.sender)}</span>${p.kind === "reply" ? "" : `<span class="tag ${p.kind === "answer" || p.kind === "closed" ? "green" : "plain"}">${KIND_WORD[p.kind] || esc(p.kind)}</span>`}</div>
      ${p.kind === "closed" && !p.text ? "" : `<div class="ptext">${esc(p.text)}</div>`}</div>`).join("");
}
function topicView(t) {
  const q = t.question, open = t.state === "open";
  const asker = t.from === "owner" ? t.to : t.from;
  let h = `<div class="topic" data-state="${esc(t.state)}"><div class="l1"><span class="tag ${roleTag(t)}">${t.from === "owner" ? `you → ${esc(t.to)}` : esc(t.from)}</span><span class="id">${tid(t)}</span>
      <span class="meta">${t.ticket ? `${esc(t.ticket)} · ${esc(t.label)}` : esc(t.label)}</span><span class="tstate" style="margin-left:auto">${owesTag(t)}</span></div>
    <div class="qtitle">${esc(t.title)}</div>`;
  if (t.ticket) h += `<button class="btn" type="button" data-open="t" data-id="${esc(t.ticket)}">Open ${esc(t.ticket)}</button>`;
  if (q) {
    h += `<div class="card"><h3>Context</h3><ul>${q.context.map(c => `<li>${esc(c)}</li>`).join("")}</ul></div>
      <h2 class="sec">Options</h2>
      ${q.options.map(o => `<div class="opt ${o.recommended ? "rec" : ""}">
        <h4>${esc(o.key)}. ${esc(o.label)} ${o.recommended ? `<span class="tag">${esc(t.from)} recommends</span>` : ""}</h4>
        <div class="meta">For</div><ul>${o.for.map(x => `<li>${esc(x)}</li>`).join("")}</ul>
        <div class="meta">Against</div><ul>${o.against.map(x => `<li>${esc(x)}</li>`).join("")}</ul></div>`).join("")}
      <div class="card"><h3>Recommendation</h3><p>${esc(q.recommendation)}</p></div>`;
  }
  h += `<h2 class="sec">Posts, oldest first</h2><div class="list tposts">${postsHtml(t)}</div>`;
  if (!open) {
    h += `<p class="note">Closed by ${t.closed_by === "owner" ? "you" : esc(t.closed_by)} at ${hm(t.closed_at)}. Nothing more can be written in it.</p></div>`;
    return h;
  }
  if (q && t.to === "owner") {
    h += `<h2 class="sec">Answer with an option</h2>
      ${q.options.map(o => `<button type="button" class="btn ${o.recommended ? "primary" : ""}" data-answer="${esc(t.id)}" data-key="${esc(o.key)}">${esc(o.key)}. ${esc(o.label)}</button>`).join("")}
      <p class="note">An option answers and closes the question.</p>`;
  }
  h += `<label class="lab" for="reply-text">Reply to ${esc(asker)}</label>
    <textarea id="reply-text" data-draft="${esc(t.id)}" placeholder="Type, dictate or paste">${esc(draft.get(t.id))}</textarea>
    <button type="button" class="btn primary" data-reply="${esc(t.id)}">Send reply</button>
    <button type="button" class="btn" data-close="${esc(t.id)}">Close the topic</button>
    <p class="note">A reply keeps the topic open and wakes ${esc(asker)}. Close sends the text above, if any, as your last word.</p></div>`;
  return h;
}
function archiveView(v) {
  return `${topicList(v.topics.concat(older), "No closed topics yet.")}${olderButton(v.next_before)}`;
}

/* "Reviewed by GPT-6.1 Terra (thorough): 3 findings, 2 fixed, 1 open. Round 2." */
function reviewSentence(r) {
  if (!r) return "Not reviewed yet.";
  const n = r.findings_open + r.findings_closed;
  const who = r.reviewers.length ? ` by ${r.reviewers.join(" and ")}` : "";
  const found = n ? `${n} finding${n === 1 ? "" : "s"}, ${r.findings_closed} fixed, ${r.findings_open} open` : "no findings";
  return `Reviewed${who} (${r.tier_words}): ${found}. Round ${r.round}.`;
}
const day = ms => new Date(ms).toLocaleDateString([], { day: "numeric", month: "short" });
function decisionRow(d) {
  const by = d.kind === "owner" ? "You" : d.decided_by || d.kind;
  const line = [by, d.ratified_by ? `ratified by ${d.ratified_by}` : d.kind === "team" ? "not yet ratified" : "", day(d.at)].filter(Boolean).join(", ");
  return `<div class="row decision${d.replaced_by ? " replaced" : ""}"><div class="dtext">${esc(d.text)}</div>
    <div class="meta">${esc(line)}${d.replaced_by ? ` · replaced by ${esc(d.replaced_by)}` : ""}</div><div class="id small">${esc(d.id)}</div></div>`;
}
/* The ticket page, in the order the owner reads it: what it is and where it is, what it is for, what done means,
   how review went, what was decided, the topics, then the steps (closed unless parked). */
function ticketView(t, [openTs, closedTs]) {
  let h = `<div class="l1"><span class="id">${esc(t.id)}</span><span class="tag plain">${esc(t.repo)}</span>${t.host ? `<span class="meta">on the ${esc(t.host)}</span>` : ""}</div>
    <div class="qtitle">${esc(t.title)}</div><div class="pos ${TONE[t.tone] || ""}">${esc(t.position)}</div>`;
  if (t.group === "ready") h += `<div class="card"><h3>Position</h3><p>On the ready list. Nothing blocks it.${t.note ? " " + esc(t.note) : ""}</p></div>`;
  if (t.park) h += `<div class="card" style="border-color:var(--red)"><h3>Parked</h3><dl class="kv">
      <dt>Reason</dt><dd>${esc(t.park.reason)}</dd><dt>Seen</dt><dd>${esc(t.park.seen)}</dd><dt>Who has it</dt><dd>${esc(t.park.who || "not known")}</dd></dl>
      ${t.question != null ? `<button class="btn primary" type="button" data-open="topic" data-id="${esc(t.question)}">Answer the question</button>` : ""}</div>`;
  const para = x => x.split(/\n{2,}/).map(p => `<p>${esc(p)}</p>`).join("");
  if (t.problem != null) h += `<div class="card" data-part="problem"><h3>Problem</h3>${para(t.problem)}</div>`;
  if (t.after != null) h += `<div class="card" data-part="after"><h3>After this</h3>${para(t.after)}</div>`;
  if (t.problem == null && t.after == null) h += `<div class="card" data-part="intro"><h3>What it is for</h3>${t.intro ? para(t.intro) : `<p class="meta">This ticket does not say what it is for.</p>`}</div>`;
  if (t.done_when.length) h += `<div class="card" data-part="done-when"><h3>Done when</h3><ul>${t.done_when.map(x => `<li>${esc(x)}</li>`).join("")}</ul></div>`;
  h += `<div class="card" data-part="review"><h3>Review</h3><p>${esc(reviewSentence(t.review))}</p></div>`;
  const live = t.decisions.filter(d => !d.replaced_by), replaced = t.decisions.filter(d => d.replaced_by);
  h += `<div class="card" data-part="decisions"><h3>Decisions</h3>${live.length ? `<div class="list">${live.map(decisionRow).join("")}</div>` : `<p class="meta">None recorded.</p>`}
    ${replaced.length ? `<details class="replaced"><summary>Show replaced (${replaced.length})</summary><div class="list">${replaced.map(decisionRow).join("")}</div></details>` : ""}</div>`;
  if (!openTs || !closedTs) h += failed(detailSources()[1]);
  else if (openTs.topics.length + closedTs.topics.length + older.length) h += `<h2 class="sec" data-part="topics">Topics, open first</h2>${topicList(openTs.topics.concat(closedTs.topics, older), "None.")}${olderButton(closedTs.next_before)}`;
  if (t.steps.length) h += `<details class="card" data-part="steps"${t.group === "parked" ? " open" : ""}><summary><h3>Steps</h3></summary><ol class="tl">${t.steps.map(s => `<li class="${s.state === "done" ? "" : esc(s.state)}"><span class="t">${hm(s.at)}</span><span class="dot" aria-hidden="true"></span><span class="what">${esc(s.text)}${s.state === "now" ? ' <span class="sr">(current)</span>' : ""}</span></li>`).join("")}</ol></details>`;
  const links = [];
  if (httpsOnly(t.pr_url)) links.push(`<a href="${esc(t.pr_url)}" target="_blank" rel="noopener noreferrer" data-ext="PR #${esc(t.pr)}">PR #${esc(t.pr)}</a>`);
  if (httpsOnly(t.issue_url)) links.push(`<a href="${esc(t.issue_url)}" target="_blank" rel="noopener noreferrer" data-ext="issue #${esc(t.issue)}">Issue #${esc(t.issue)}</a>`);
  if (links.length) h += `<div class="card"><h3>Links</h3><div class="linkrow">${links.join("")}</div></div>`;
  if (t.group === "flight" || t.group === "parked") h += `<button type="button" class="btn danger" data-action="stop-lane" data-lane="${esc(t.id)}">Stop this lane</button>`;
  return h;
}

function roleView(r, topics) {
  return `<h2 class="sec" style="margin-top:8px">Doing</h2>
    <div class="card" style="margin-top:0"><div class="doing">${esc(r.doing || "no status set")}</div><div class="meta">${r.since ? `since ${hm(r.since)}, set by ${esc(r.name)}` : ""}</div></div>
    <h2 class="sec">Waiting on</h2>
    <div class="list">${r.waiting.length ? r.waiting.map(w => `<div class="row" style="min-height:44px">${esc(w)}</div>`).join("") : `<div class="row meta">Nothing.</div>`}</div>
    <h2 class="sec">Open topics with you</h2>
    ${topics ? topicList(topics.topics, "None open.") : failed(detailSources()[1])}
    <button type="button" class="btn primary" style="margin-top:10px" data-note="${esc(r.name)}">Leave a note</button>
    <h2 class="sec">Posted today, newest first</h2>
    <div class="list">${r.posts.length ? r.posts.map(p => `<div class="row"><div class="l1"><span class="meta" style="min-width:42px">${hm(p.at)}</span><span class="tag ${tagFor(p.kind)}">${esc(p.kind)}</span>${p.decision && p.decision.id ? `<span class="id">${esc(p.decision.id)}</span>` : ""}</div>${postHtml(p)}</div>`).join("") : `<div class="row meta">Nothing yet.</div>`}</div>`;
}

/* ---------- confirm sheet ---------- */
/* The sheet is shown before yardd says whether this press needs the passkey ([console] signed_writes), and the page keeps
   no copy of that setting, so the note promises only what holds under both. */
const PASSKEY = `<div class="pk">Keep list</div><p class="note">yardd acts once, and only for your signed-in session. If it asks for your passkey, your device does when you confirm. The press is recorded on the board with the time, your name as owner and the passkey's name.</p>`;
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
    "restart-role": ["Restart a role", `<p>The role's process stops and starts again. It rereads its status, its posts and your notes; nothing on the board is lost. Lanes keep running.</p>`
      + (need === "roles" ? picker(data.roles.roles.map(r => [r.name, r.doing || ""])) : "")],
    "restart-workers": ["Restart yardd's workers", `<p>The worker processes on each lane host restart. Running builds and checks are stopped and rerun from their last step; lanes resume from the event log. The store is not touched.</p>`],
    "stop-lane": ["Stop a lane", `<p>The lane's current job is cancelled and the ticket is parked with the reason "stopped by you". Its worktree and PR stay.</p>`
      + (need === "tickets" ? picker(data.tickets.tickets.filter(t => t.group === "flight" || t.group === "parked").map(t => [t.id, t.position, t.id === lane])) : "")]
  }[k];
  if (!H) return;
  openSheet(`<h3 id="sheet-title">${H[0]}</h3>${H[1]}`, v => {
    const body = k === "restart-role" ? { role: v } : k === "stop-lane" ? { ticket: v } : {};
    return send(`actions/${k}`, body, `${H[0]}${v ? " " + v : ""}: recorded on the board`, true);
  }, "Confirm");
}

/* ---------- events ---------- */
document.addEventListener("click", async e => {
  const b = e.target.closest("button, a");
  if (!b) return;
  const d = b.dataset;
  if (d.tab) { navigate(d.tab, null); return; }
  if (d.seg) { state.tseg = d.seg; render(); return; }
  if (d.filter) {
    const was = tabSource();
    state.afilter = d.filter;
    // The CI filter reads another endpoint: draw once it has loaded, not before.
    if (tabSource() !== was) refresh().then(render); else render();
    return;
  }
  if (d.back !== undefined) { navigate(state.tab, null); return; }
  if (d.ext && FIXTURES) { e.preventDefault(); toast(`Opens ${d.ext} on GitHub`); return; }
  if (d.open) { pendingSrc = d.src || null; navigate(state.tab, { kind: d.open, id: d.id }); return; }
  if (d.action === "pause" || d.action === "resume") {   // one press: a 409 confirm, not a sheet, asks when it matters
    if (!b.disabled) await send(`actions/${d.action}`, {}, d.action === "pause" ? "Launching paused" : "Launching resumed", true);
    return;
  }
  if (d.action) { sheetForAction(d.action, d.lane); return; }
  if (d.older) {
    if (b.disabled) return;
    b.disabled = true;
    const ok = await loadOlder(d.older);
    b.disabled = false;
    if (ok) renderDetail(false);
    return;
  }
  if (d.answer !== undefined) {
    const t = data[`topics/${d.answer}`];
    if (!t || t.state !== "open") { toast("Already closed"); return; }
    const o = t.question.options.find(x => x.key === d.key);
    openSheet(`<h3 id="sheet-title">Answer ${esc(t.from)} with ${esc(o.key)}</h3><p class="meta">${esc(t.title)}</p><p><strong>Your answer:</strong> ${esc(o.key)}. ${esc(o.label)}</p>
      <p>This closes the question. ${t.ticket ? `${esc(t.ticket)} relaunches when ${esc(t.from)} records it.` : `${esc(t.from)} acts on it.`}</p>`,
      async () => {
        const sent = await send(`questions/${t.id}/answer`, { option: o.key }, "Answer recorded on the board", !!t.keep_list);
        if (sent) { draft.set(t.id, ""); $("#sheet").close(); navigate(state.tab, null); }
        return sent;
      }, "Send", !t.keep_list);
    return;
  }
  if (d.reply) {
    const ta = $("#reply-text"), text = ta.value.trim();
    if (!text) { ta.focus(); toast("Write a reply first"); return; }
    if (b.disabled) return;
    b.disabled = true;
    const sent = await send(`topics/${d.reply}/reply`, { text }, "Reply sent").finally(() => { b.disabled = false; });
    if (sent) {
      // Clear only what was sent: a box edited while the request was out keeps its newer text and draft.
      const box = $("#reply-text"), now = box && box.dataset.draft === d.reply ? box.value : draft.get(d.reply);
      if (now.trim() === text) { draft.set(d.reply, ""); if (box && box.dataset.draft === d.reply) box.value = ""; }
    }
    return;
  }
  if (d.close) {
    const t = data[`topics/${d.close}`];
    const text = $("#reply-text").value.trim();
    openSheet(`<h3 id="sheet-title">Close this topic</h3><p class="meta">${esc(t ? t.title : "")}</p>
      ${text ? `<p><strong>Your last word:</strong> ${esc(text)}</p>` : "<p>Closes it with no text.</p>"}<p>Nothing more can be written in it after this.</p>`,
      async () => {
        const sent = await send(`topics/${d.close}/close`, text ? { text } : {}, "Topic closed");
        if (sent) { draft.set(d.close, ""); $("#sheet").close(); navigate(state.tab, null); }
        return sent;
      }, "Close it", true);
    return;
  }
  if (d.note) {
    const name = d.note, key = `note.${name}`;
    openSheet(`<h3 id="sheet-title">Leave a note for ${esc(name)}</h3>
      <label class="lab" for="note-text" style="margin-top:4px">Note</label>
      <textarea id="note-text" data-draft="${esc(key)}" placeholder="What should ${esc(name)} look at?">${esc(draft.get(key))}</textarea>
      <p class="note">Opens a topic and wakes the role. Its reply shows in the topic and under Needs you.</p>`,
      async () => {
        const sent = await send(`roles/${encodeURIComponent(name)}/notes`, { text: $("#note-text").value.trim() }, `Note delivered to ${name}`);
        if (sent) { draft.set(key, ""); if (sent.topic != null) { $("#sheet").close(); navigate(state.tab, { kind: "topic", id: String(sent.topic) }); } }
        return sent;
      }, "Send note", true,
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
/* ---------- keys ----------
   What a key press does, or null. Keys do nothing while a text field has focus, except Esc and the send chord;
   the field itself gets no handler, so dictation and paste work as before. */
const KEYS = [["j or ↓", "Next row"], ["k or ↑", "Previous row"], ["Enter", "Open the row"], ["Esc", "Close a sheet, or clear the selection"],
  ["g then n, t, r, a, s", "Needs you, Tickets, Roles, Activity, System"], ["r", "Reply box of the open topic"], ["⌘ or Ctrl + Enter", "Send the reply"], ["?", "This list"]];
const G_TABS = { n: "needs", t: "tickets", r: "roles", a: "activity", s: "system" };
function keyAction(e, { typing, sheet, g }) {
  if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) return typing ? "send" : null;
  if (e.key === "Escape") return sheet ? null : "clear";   // the dialog closes itself on Esc
  if (typing || sheet || e.metaKey || e.ctrlKey || e.altKey) return null;
  if (g && G_TABS[e.key]) return `tab:${G_TABS[e.key]}`;
  return { j: "next", ArrowDown: "next", k: "prev", ArrowUp: "prev", g: "g", r: "reply", "?": "help" }[e.key] || null;
}
const isField = el => !!el && (el.tagName === "TEXTAREA" || el.tagName === "SELECT" || (el.tagName === "INPUT" && !["radio", "checkbox", "button"].includes(el.type)) || el.isContentEditable);
let gAt = 0;
document.addEventListener("keydown", e => {
  const act = keyAction(e, { typing: isField(document.activeElement), sheet: $("#sheet").open, g: Date.now() - gAt < 1500 });
  gAt = 0;
  if (!act) return;
  if (act === "g") { gAt = Date.now(); return; }
  if (act === "send") {
    const id = document.activeElement.id;
    const b = id === "reply-text" ? $("#detail [data-reply]") : id === "note-text" ? $('#sheet [data-sheet="ok"]') : null;
    if (b) { e.preventDefault(); b.click(); }
    return;
  }
  if (act === "clear") { if (state.detail) navigate(state.tab, null); return; }
  if (act.startsWith("tab:")) { navigate(act.slice(4), null); return; }
  if (act === "next" || act === "prev") {
    if (state.detail && !wide()) return;   // the phone's detail covers the list: arrows scroll it
    const rows = listRows(), cur = rows.indexOf(document.activeElement);
    const i = step(rows.length, cur >= 0 ? cur : rows.findIndex(b => b.getAttribute("aria-current") === "true"), act === "next" ? 1 : -1);
    if (i < 0) return;
    e.preventDefault(); rows[i].focus(); rows[i].scrollIntoView({ block: "nearest" });
    return;
  }
  if (act === "reply") { const ta = $("#reply-text"); if (ta) { e.preventDefault(); ta.focus(); } return; }
  if (act === "help") {
    $("#sheet-body").innerHTML = `<h3 id="sheet-title">Keys</h3><dl class="kv keys">${KEYS.map(([k, v]) => `<dt><kbd>${esc(k)}</kbd></dt><dd>${esc(v)}</dd>`).join("")}</dl>
      <p class="note">Keys do nothing while you type, except Esc and the send chord.</p>
      <div class="acts"><button type="button" class="btn" data-sheet="cancel">Close</button></div>`;
    $("#sheet").showModal();
  }
});

render();
renderFoot();
applyRoute(parseRoute(location.hash));
refresh();
