"use strict";
/* Yard console: the board, with the owner on it. Reads the API in docs/design/console-api.md.
   From 900px the left column and the list, or a channel, with the open thread beside it, each boundary a handle that
   drags; under it a row of chips,
   the list, and a thread that covers the list. ?fixtures=1 reads fixtures/ instead and sends nothing. */

const FIXTURES = new URLSearchParams(location.search).get("fixtures") === "1";
const POLL_MS = 10000;
const FETCH_MS = 8000; // a request that has not finished by then fails, so a stalled one cannot hold the poll
const TRIAGE = "surveyor"; // [console] triage, by default
const OWNER = "owner"; // the owner's name: a sender, an addressee, a member, a `by`
const OWNER_KIND = "owner"; // the kind of an owner's decision or wait; stored, so it does not follow OWNER
const state = {
  view: "inbox", open: null,   // open: { kind: "topic" | "new" | "t" | "r", id }
  sel: null,                   // the post a reply quotes
  pick: null,                  // { post, key }: the answer option selected
  panel: null,                 // the open panel above the box: { kind: "role" | "chan", at: where its @ or # stands, mark: the marked row }
  ask: null, continues: null,  // ask: { role, quote } a card's Ask <role> starts a thread with
  shown: new Set(),            // topics whose summary is shown
  full: null,                  // the id of the open thread whose whole title shows under its bar
  unfolded: new Set(),         // answered questions unfolded with Show, and folds (a long post, a code excerpt) opened, by key; a poll keeps them, leaving the thread clears them
  everyone: new Set(),         // topics whose header lists every member, not only the active ones
  menu: null,                  // the post whose menu is open from 900px: { pid, keyed: when a key opened it }
  jump: null,                  // a post's address being opened: { topic, post }, until the thread is drawn
  row: null,                   // the Settings row whose screen is open: "models", "passkey/3"; null for Settings itself
  marked: null,                // the post a post's address opened, marked for 2 seconds: { id, until }
  solo: false,                 // from 900px, the open thread by itself, without its channel (?solo=1 in the address)
  kept: null,                  // the thread kept while System shows, opened again when another place is picked
  blockedAll: false            // System's "Blocked on a ticket" shows every row, not the first ten; the page's alone, never kept
};
const data = {};   // endpoint name -> parsed JSON
const raw = {};    // endpoint name -> response text, to skip redraws when nothing changed
const errors = {}; // endpoint name -> message of the last failed load
let updatedAt = null;

/* ---------- loading ---------- */
const PAGE = 20; // closed topics per page, as yardd pages them
const STARTED = 30; // a channel's threads per page, in started order
/* The thread lists; a ticket page and a role sheet still read the topic lists of the sections before amendment 2. */
const threadQuery = name => name.startsWith("topics?") && !/[?&](ticket|role)=/.test(name);
function source(name) {
  if (!FIXTURES) return `api/${name}`;
  if (name.startsWith("topics?")) return threadQuery(name) ? "fixtures/threads.json" : "fixtures/topics.json";
  if (/^topics\/\d+$/.test(name)) return `fixtures/threads/${name.slice(7)}.json`;
  // A page before keeps its cursor in the address, so a test's server can answer it as yardd would; a file server ignores it.
  const before = new URLSearchParams(name.split("?")[1] || "").get("before");
  return `fixtures/${name.split("?")[0]}.json` + (before != null ? `?before=${encodeURIComponent(before)}` : "");
}
/* Fixtures mode: a list file holds every topic, so the app applies the query itself, as yardd would. */
function fixtureTopics(name, text) {
  const q = new URLSearchParams(name.split("?")[1]);
  const st = q.get("state") || "open", role = q.get("role"), ticket = q.get("ticket"), before = q.get("before");
  let ts = JSON.parse(text).topics.filter(t => t.state === st && (!role || t.from === role || t.to === role) && (!ticket || t.ticket === ticket));
  if (st === "open") return JSON.stringify({ topics: ts.sort((a, b) => a.last_at - b.last_at), next_before: null });
  // yardd pages by the closing post's id. Real summaries do not carry it; the fixture adds it as closed_post.
  ts = ts.sort((a, b) => b.closed_post - a.closed_post).filter(t => !before || t.closed_post < Number(before));
  const page = ts.slice(0, PAGE);
  return JSON.stringify({ topics: page, next_before: ts.length > PAGE ? page[PAGE - 1].closed_post : null });
}
/* Direct: no work, the owner and one role. A triage note (sent with no role named) whose root tags a role is General: tagging
   the triage role, its addressee, adds no member (t-439). A thread sent to a role stays Direct whatever it tags. */
const isDirect = t => !t.work && t.members.length === 2 && t.members.includes(OWNER) && !(t.triage_note && (t.root_tags || []).some(n => n !== OWNER));
/* An expired permission's thread stays owed, though closed, until the owner opens it: yardd lists it with the open
   threads and owes ["owner"] (Amendment 2026-12-05 (8)). */
const owed = t => (t.state === "open" || t.kind === "permission") && Array.isArray(t.owes) && t.owes.includes(OWNER);
function fixtureThreads(name, text) {
  const q = new URLSearchParams(name.split("?")[1]), st = q.get("state") || "open";
  const all = JSON.parse(text).topics, streams = new Set(((data.nav || {}).works || []).filter(w => w.kind === "stream").map(w => w.slug));
  const mine = t => t.members.includes(OWNER) && (!streams.has(t.work) || owed(t));
  const keep = t => (st === "any" || t.state === st || (st === "open" && owed(t))) && (
    q.get("all") ? true : q.get("needs") ? owed(t) : q.get("work") ? t.work === q.get("work")
      : q.get("general") ? mine(t) && !t.work && !isDirect(t) : mine(t));
  const kept = all.filter(keep);
  // In started order: the newest 30 roots below `before`, oldest first within the page, as yardd pages a channel.
  if (q.get("order") === "started") {
    const below = kept.filter(t => !q.get("before") || t.id < Number(q.get("before"))).sort((a, b) => b.id - a.id), page = below.slice(0, STARTED).reverse();
    return JSON.stringify({ topics: page, next_before: below.length > STARTED ? page[0].id : null });
  }
  if (st === "open") return JSON.stringify({ topics: kept, next_before: null });
  // Closed pages by the closing post, any by the last post: newest first, 20 to a page, as yardd does.
  const cursor = t => st === "closed" ? t.closed_post : t.last_id, before = Number(q.get("before")) || Infinity;
  const rows = kept.filter(t => cursor(t) < before).sort((a, b) => cursor(b) - cursor(a));
  const page = rows.slice(0, 20);
  return JSON.stringify({ topics: page, next_before: rows.length > 20 ? cursor(page[19]) : null });
}
/* A poll names this browser's notification device while the page is in view, so yardd sends that device nothing. */
function getJSON(url) {
  const headers = { Accept: "application/json" }, device = !FIXTURES && !document.hidden && store.get(PUSH_DEVICE);
  if (device) headers["X-Yard-Visible"] = device;
  return fetch(url, { cache: "no-store", headers, signal: AbortSignal.timeout(FETCH_MS) });
}
async function load(name) {
  try {
    const r = await getJSON(source(name));
    if (!r.ok) throw new Error(`HTTP ${r.status}`);
    let text = await r.text();
    if (FIXTURES && name.startsWith("topics?")) text = threadQuery(name) ? fixtureThreads(name, text) : fixtureTopics(name, text);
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
/* The list behind a view. */
function listSource(view = state.view) {
  if (view === "system") return "system";
  if (view === "settings") return "settings";
  if (view === "search" || view === "hidden") return "nav";   // search reads on each key, not on the poll
  if (view.startsWith("dm/")) return `direct/${encodeURIComponent(view.slice(3))}`;
  // A channel reads as a chat: every thread, open or done, by when it started (Amendment 2026-12-05 (5), (10)).
  if (view.startsWith("w/")) return `topics?work=${encodeURIComponent(view.slice(2))}&state=any&order=started`;
  if (view === "general") return "topics?general=1&state=any&order=started";
  // Inbox is the owner's own open threads: those that need the owner first, then "Yours, nothing needed".
  return { inbox: "topics?state=open", all: "topics?all=1&state=any" }[view] || "topics?state=open";
}
/* The endpoints behind the open item; the first is its main one. */
function openSources() {
  const o = state.open;
  if (!o || o.kind === "new") return [];
  const id = encodeURIComponent(o.id);
  if (o.kind === "t") return [`tickets/${id}`, `topics?state=open&ticket=${id}`, `topics?state=closed&ticket=${id}`];
  if (o.kind === "r") return [`roles/${id}`, `topics?state=open&role=${id}`, `roles/${id}/activations?days=7`];
  if (o.kind === "s") return [];   // a run's events are read by syncRun, which appends
  return [`topics/${id}`];
}
/* System's fix rounds by cause over the last 7 days (review-rounds.md section 1e). */
const ROUNDS = "rounds?days=7";
/* System's misses table (roles.md section 9): the role list, then each role's last 7 days. */
const missSource = name => `roles/${encodeURIComponent(name)}/activations?days=7`;
function systemSources() {
  if (state.view === "settings") return ["system", "roles"];   // Settings reads its passkeys, backups, answers and version from System
  if (state.view !== "system") return [];
  return ["roles", ROUNDS, "push", ...(data.roles ? data.roles.roles.filter(r => r.name !== OWNER).map(r => missSource(r.name)) : [])];
}
/* The open thread is read as soon as it is on screen: the page tells yardd the newest post it shows, when the
   thread opens and when a post arrives in it (console-api.md, Amendment 5). yardd keeps the highest.
   The write signs in and goes again like any other when the session is gone. The thread's row drops its unread mark
   only once yardd has taken the write (seenOk), so a refused one leaves it. A refused sign-in is not asked again
   until a newer post arrives, so a poll does not raise the passkey prompt every few seconds. */
const told = {}, seenOk = {};
async function sendSeen(id, post) {
  const path = `api/topics/${id}/seen`;
  let [r, j] = await postJSON(path, { post });
  if (needsSignIn(r, j)) {
    try { await signIn(); } catch { return "refused"; }
    [r, j] = await postJSON(path, { post });
  }
  return r.ok;
}
function markSeen() {
  const o = state.open, v = o && o.kind === "topic" ? data[`topics/${o.id}`] : null;
  if (!v || told[v.id] >= v.last_id) return;
  told[v.id] = v.last_id;
  const post = v.last_id;
  if (FIXTURES) { seenOk[v.id] = post; return; }   // fixtures send nothing: the open thread counts as seen
  sendSeen(v.id, post).then(ok => {
    if (ok === true) { seenOk[v.id] = Math.max(seenOk[v.id] || 0, post); render(); } else if (ok !== "refused") delete told[v.id];
  }, () => delete told[v.id]);
}
/* Polls what is on screen, plus nav for the counts. */
let loading = false, again = false;
async function refresh() {
  if (loading) { again = true; return; }   // what is on screen may have changed: run once more when this pass ends
  loading = true;
  try {
    do {
      again = false;
      [...ticketIds].filter(([, known]) => known === false).forEach(([id]) => askTicket(id));   // not awaited: a stalled ticket endpoint must not hold up the polls below
      const names = new Set(["nav", listSource()]);
      openSources().forEach(n => names.add(n));
      systemSources().forEach(n => names.add(n));
      const changed = await Promise.all([...names].map(load).concat(marksFile ? [] : [loadMarks()]));
      if (systemSources().some(n => !names.has(n))) again = true;   // the role list just arrived: read each role's days too
      for (const n of Object.keys(errors)) if (!names.has(n)) delete errors[n];   // an endpoint no longer on screen is not polled, so its error would never clear
      if (await syncOlder()) changed.push(true);
      if (await syncChatOlder()) changed.push(true);
      if (chatOlder.want != null) await loadBackTo();   // a quote pressed while the list could not load
      if (await syncListOlder()) changed.push(true);
      if (await syncSessions()) changed.push(true);
      if (![...names].some(n => errors[n])) updatedAt = Date.now();
      markSeen();
      if (changed.some(Boolean) || waitStale()) { render(); renderOpen(false); }
      syncBadge();
      renderFoot();
      Object.keys(unsure).forEach(k => { if (unsure[k].failed) readBack(k); });   // a read-back that could not read tries again
      if (![...names].some(n => errors[n])) retryPictures();   // yardd answered every read: a picture that failed may be asked for again
    } while (again);
  } finally { loading = false; }
}
/* Every 10 s; every 5 s while a thread is open, so a role's reply shows without a reload. */
let tick = 0;
setInterval(() => {
  tick++;
  if (document.hidden || $("#sheet").open) return;
  if (tick % 2 === 0 || (state.open && state.open.kind === "topic")) refresh();
}, POLL_MS / 2);
document.addEventListener("visibilitychange", () => { if (!document.hidden) { retryPictures(); refresh(); } });

/* ---------- writes ---------- */
/* Writes come in two tiers (identities.md section 4). A reply, a close, a note and an answer to a question without
   keep_list go out on the session cookie alone. A keep-list answer, a new standing channel, every action button and a park's unpark and move are one-use: yardd issues a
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
  if (typeof PublicKeyCredential === "undefined" || !PublicKeyCredential.parseRequestOptionsFromJSON) throw new Error("this browser has no passkeys here: open Yard over https");
  return (await navigator.credentials.get({ publicKey: PublicKeyCredential.parseRequestOptionsFromJSON(publicKey) })).toJSON();
}
/* Passkeys work only at the console's own address. On a loopback page whose origin is another host, say so in
   a sheet of its own, which stands over any thread or confirm sheet, and try nothing the browser would refuse. */
async function signIn() {
  const target = typeof originTarget === "undefined" ? null : await originTarget();
  if (target) {
    const s = $("#signin");
    $("#signin-body").innerHTML = `Passkeys work only at Yard's own address: <a href="${esc(target)}">${esc(new URL(target).origin)}</a>. Open it there and sign in. Text you have not sent stays in this page: copy it first.`;
    if (!s.open) s.showModal();
    throw new Error("passkeys work only at Yard's own address");
  }
  let [r, j] = await postJSON("auth/login/options", {});
  if (!r.ok) throw new Error(why(j, r));
  [r, j] = await postJSON("auth/login", { credential: await passkey(j.publicKey) });
  if (!r.ok) throw new Error(why(j, r));
  retryPictures();   // the pictures that came back 401 before the session can be read now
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
/* Resolves to yardd's reply when it accepted the write, else false. `noAnswer` is true after a false that came when the
   request had left and nothing came back (a timeout, a lost connection): the write may have happened. */
let noAnswer = false;
async function send(path, body, done, signed, sheet) {
  noAnswer = false;
  if (FIXTURES) { toast("fixtures: nothing was sent"); return false; }
  let left = false;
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
      left = true;
      const r = await fetch(url, { method: "POST", headers, body: text });
      left = false;
      const j = await r.json().catch(() => ({}));
      if (needsSignIn(r, j) && !tried) { await signIn(); continue; }
      // 409 confirm: a sheet that asked for it lists the reasons itself and asks again; any other write asks here.
      // Either way the retry takes a new challenge.
      if (r.status === 409 && j.error === "confirm" && !body.confirm) {
        if (sheet) return { confirm: [].concat(j.detail || []) };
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
  } catch (e) { noAnswer = left; toast(`Not sent: ${e.message}`); return false; }
}

/* ---------- helpers ---------- */
const $ = s => document.querySelector(s);
const esc = s => String(s == null ? "" : s).replace(/[&<>"']/g, c => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
const hm = ms => ms == null ? "" : new Date(ms).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", hour12: false });
/* A post's or a row's time: today "04:10"; one to six calendar days back "Fri 04:10"; earlier this year "28 Nov 04:10";
   an earlier year "28 Nov 2025". Calendar days in the device's time zone, never a count of hours. */
const WEEKDAY = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTH = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
function when(ms, now = Date.now()) {
  if (ms == null) return "";
  const d = new Date(ms), n = new Date(now);
  const days = Math.round((new Date(n.getFullYear(), n.getMonth(), n.getDate()) - new Date(d.getFullYear(), d.getMonth(), d.getDate())) / 864e5);   // round: a day across a clock change is 23 or 25 hours
  if (days <= 0) return hm(ms);
  if (days < 7) return `${WEEKDAY[d.getDay()]} ${hm(ms)}`;
  if (d.getFullYear() === n.getFullYear()) return `${d.getDate()} ${MONTH[d.getMonth()]} ${hm(ms)}`;
  return `${d.getDate()} ${MONTH[d.getMonth()]} ${d.getFullYear()}`;
}
const cap = s => s ? s[0].toUpperCase() + s.slice(1) : "";
const nameOf = n => n === OWNER ? "You" : n === "yardd" ? "Yard" : cap(n);
const andList = a => a.length < 2 ? a.join("") : `${a.slice(0, -1).join(", ")} and ${a[a.length - 1]}`;
const firstLine = s => String(s || "").split("\n")[0];
const headOf = p => p.headline || firstLine(p.text);
/* Drafts: a half-written post survives a reload. Kept on every input event, cleared when yardd accepts the write. */
const DRAFT = k => `yard.draft.${k}`;
const store = {
  get: k => { try { return localStorage.getItem(k); } catch { return null; } },
  set: (k, v) => { try { v ? localStorage.setItem(k, v) : localStorage.removeItem(k); } catch { /* storage off */ } }
};
/* A draft keeps its picks (Amendment 2026-12-07 (17)): saved with its text, cleared with it. */
const PICKS = k => `yard.picks.${k}`;
const draft = { get: k => store.get(DRAFT(k)) || "", set: (k, v) => { store.set(DRAFT(k), v); if (!v) store.set(PICKS(k), ""); } };
/* Unread is yardd's, from the owner's last look; the open thread's row shows none while the page tells yardd. */
const unread = t => t.unread && !(state.open && state.open.kind === "topic" && String(state.open.id) === String(t.id) && seenOk[t.id] >= (t.last_id || 0));
/* A left-column row is marked while it holds an unread thread, by yardd's own count of them (the owner's last look
   is kept by yardd). The mark is no count and uses no amber. */
const rowUnread = row => !!row && row.unread > 0;
const httpsOnly = u => typeof u === "string" && u.startsWith("https://") ? u : null;
const failed = name => `<div class="empty">${errors[name] ? `Could not load: ${esc(errors[name])}` : "Loading…"}</div>`;
const works = () => (data.nav ? data.nav.works : []);
const workOf = slug => works().find(w => w.slug === slug);
const roles = () => (data.nav ? data.nav.direct.map(d => d.role) : []);
const placeOf = t => t.work ? (workOf(t.work) ? workOf(t.work).name : t.work) : isDirect(t) ? `Direct with ${nameOf(t.members.find(m => m !== OWNER))}` : "General";
/* Role marks (console-api.md, Role marks): yardd's nav gives each role's glyph and colour names, and marks.json,
   the file yardd embeds, holds their drawings and values. The owner and yardd have fixed glyphs in the text colour.
   Until the file has loaded, or for a name it does not hold, a mark is the sender's initial. */
let marksFile = null;
async function loadMarks() {
  try {
    const r = await getJSON("marks.json");
    if (!r.ok) return false;
    marksFile = JSON.parse(await r.text());
    return true;
  } catch { return false; }
}
function markOf(n) {
  if (n === OWNER) return { glyph: "owner" };
  if (n === "yardd") return { glyph: "yard" };   // a role may be named yard: only yardd's posts take the glyph
  const nav = data.nav || {}, row = (nav.direct || []).find(d => d.role === n);
  return ((nav.roles || {})[n] || {}).mark || (row && row.mark) || null;
}
function markDraw(n) {
  const m = markOf(n), f = marksFile;
  if (!m || !f) return null;
  const g = f.glyphs.concat(f.fixed).find(x => x.name === m.glyph), c = m.colour ? f.colours.find(x => x.name === m.colour) : null;
  return g ? { path: g.path, colour: c ? c.light : null, dark: c ? c.dark : null } : null;
}
/* The light value, and the dark one that app.css swaps in when the device is dark. */
const roleStyle = n => { const d = markDraw(n); return d && d.colour ? ` style="--role:${esc(d.colour)}${d.dark ? `;--role-dark:${esc(d.dark)}` : ""}"` : ""; };
/* Pictures (Amendment 2026-12-05 (6)): nav gives the content hash of a role's or the owner's picture. It is drawn in a
   circle over the mark, which shows while it loads and stays when it fails: a picture that fails is not asked for again
   until its hash changes, the owner signs in, a refresh succeeds, or the page comes back to the front
   (a failure may be only a lost session or a dropped connection). */
const brokenPictures = new Set();
function retryPictures() {
  if (!brokenPictures.size) return;
  brokenPictures.clear();
  render(); renderOpen(false);
}
const ownPicture = () => !!((data.nav || {}).owner || {}).picture;
function pictureUrl(n) {
  const nav = data.nav || {}, hash = n === OWNER ? (nav.owner || {}).picture : n === "yardd" ? null : ((nav.roles || {})[n] || {}).picture;
  const url = hash ? `api/pictures/${encodeURIComponent(n)}?v=${encodeURIComponent(hash)}` : null;
  return url && !brokenPictures.has(url) ? url : null;
}
const mark = (n, sm) => {
  const d = markDraw(n), cls = `mark${sm ? " sm" : ""}`, url = pictureUrl(n);
  const pic = url ? `<img class="pic" src="${esc(url)}" alt="" decoding="async">` : "";
  if (!d) return `<span class="${cls}" data-role="${esc(n)}" aria-hidden="true">${esc(nameOf(n)[0])}${pic}</span>`;
  return `<span class="${cls} glyph${d.colour ? "" : " fixed"}" data-role="${esc(n)}"${roleStyle(n)} aria-hidden="true"><svg viewBox="0 0 24 24" fill-rule="evenodd"><path d="${esc(d.path)}"/></svg>${pic}</span>`;
};
/* Load and error do not bubble: caught on the way down. A loaded picture hides the mark under it; a failed one goes. */
document.addEventListener("load", e => { const t = e.target; if (t && t.classList && t.classList.contains("pic")) t.parentNode.classList.add("pic-on"); }, true);
document.addEventListener("error", e => {
  const t = e.target;
  if (!t || !t.classList || !t.classList.contains("pic")) return;
  brokenPictures.add(t.getAttribute("src"));
  t.parentNode.classList.remove("pic-on");
  t.remove();
}, true);

function toast(msg) {
  const t = $("#toast"); t.textContent = ""; t.textContent = msg;   // always rendered: a region that appears with its text is not announced
  clearTimeout(toast.h); toast.h = setTimeout(() => { t.textContent = ""; }, 2600);
}
let footErr = false;
function renderFoot() {
  const f = $("#foot");
  const errs = Object.entries(errors);
  if (errs.length > 0 !== footErr) { footErr = errs.length > 0; toast(footErr ? "Could not reach yardd" : "yardd is back"); if (!footErr) retryPictures(); }   // the footer is not a live region
  f.classList.toggle("err", errs.length > 0);
  f.textContent = errs.length
    ? `Could not reach yardd (${errs[0][1]}).${updatedAt ? ` Showing data from ${hm(updatedAt)}.` : ""}`
    : FIXTURES ? "Fixtures: fake data. Nothing is sent." : updatedAt ? `Updated ${hm(updatedAt)}` : "";
}
/* Markdown (console-cards.md, Markdown in the page): the vendored parser, HTML off, so raw HTML is drawn as its
   characters. A single newline stays a line break. Only http and https become links, each opening in a new tab with
   no referrer; a link that starts with # and holds only letters, digits, -, _ and / is a route of this page, drawn as a
   same-page link with no new tab; an image is drawn as its link and any other link as text, so nothing a post names is loaded.
   #<post id> outside code jumps to that post: in this thread when it is here, else to its thread. t-<n> outside code
   opens that ticket's page once yardd says it holds the ticket. */
const md = markdownit({ html: false, breaks: true, linkify: true });
md.disable("image");
md.linkify.set({ fuzzyLink: false, fuzzyEmail: false });
const pageRoute = url => /^#[A-Za-z0-9_\/-]+$/.test(url);
md.validateLink = url => /^https?:\/\//i.test(url) || pageRoute(url);
md.renderer.rules.link_open = (tokens, i, opts, env, self) => {
  if (!tokens[i].attrGet("data-post") && !tokens[i].attrGet("data-ticket") && !pageRoute(tokens[i].attrGet("href") || "")) { tokens[i].attrSet("target", "_blank"); tokens[i].attrSet("rel", "noopener noreferrer"); }
  return self.renderToken(tokens, i, opts);
};
/* A ref follows no word, path or handle character, so "See [t-214]" and "ticket:t-214" link and "pre-t-5" and "a/t-5" do not. */
const INSIDE_WORD = /[\w\-/#@.]/;
md.core.ruler.push("post_ref", s => {
  const text = c => { const x = new s.Token("text", "", 0); x.content = c; return x; };
  for (const block of s.tokens) {
    if (block.type !== "inline") continue;
    const out = [];
    let inLink = 0, last = "";   // last: the last visible character before this token; a tag such as <strong> adds none
    for (const t of block.children) {
      if (t.type === "link_open") inLink++;
      if (t.type === "link_close") inLink--;
      if (t.type !== "text" || inLink) {
        if (/break$/.test(t.type)) last = "";
        else if (t.type === "code_inline" || t.type === "link_close") last = "x";
        out.push(t);
        continue;
      }
      const opens = !last || !INSIDE_WORD.test(last);   // a ref may open the visible text or follow any character that is not part of a word or path
      let at = 0;
      for (const m of t.content.matchAll(/(?<![\w\-/#@.])(?:#(\d+)|(t-\d+))\b/g)) {
        if (m.index === 0 && !opens) continue;
        if (m[2] && !ticketKnown(m[2])) continue;   // a ticket yardd does not hold stays text
        out.push(text(t.content.slice(at, m.index)));
        const open = new s.Token("link_open", "a", 1), id = m[1];
        open.attrs = m[2] ? [["href", `#${state.view}/t/${m[2]}`], ["data-ticket", m[2]]]
          : [["href", s.env.ids && s.env.ids.has(Number(id)) ? `#post-${id}` : `#${state.view}/topic/${id}`], ["data-post", id]];
        out.push(open, text(m[2] || `#${id}`), new s.Token("link_close", "a", -1));
        at = m.index + m[0].length;
      }
      out.push(at ? text(t.content.slice(at)) : t);
      if (t.content) last = t.content.slice(-1);
    }
    block.children = out;
  }
});
/* Text a role or the owner wrote, as Markdown, in a div of class cls. ids: the posts on screen, which a #<id> jumps to in place. */
const mdHtml = (text, ids, cls) => `<div class="${cls ? cls + " " : ""}md">${md.render(String(text == null ? "" : text), { ids })}</div>`;
/* Markdown led by a label, given as HTML, in its first paragraph. */
function labelled(label, text, ids, cls) {
  const h = md.render(String(text == null ? "" : text), { ids });
  return `<div class="${cls} md">${h.startsWith("<p>") ? `<p>${label} ${h.slice(3)}` : `<p>${label}</p>${h}`}</div>`;
}
/* Which ticket ids yardd holds: true or false once it answered, null while asking. An id stays text until it is known;
   one yardd did not hold is asked again at each refresh, since the ticket may be opened while the page stays open. */
const ticketIds = new Map();
function ticketKnown(id) {
  const known = ticketIds.get(id);
  if (known === undefined) askTicket(id);
  return !!known;
}
async function askTicket(id) {
  ticketIds.set(id, null);
  try {
    const r = await getJSON(source(`tickets/${encodeURIComponent(id)}`));
    if (!r.ok && r.status !== 404) throw new Error(`HTTP ${r.status}`);
    ticketIds.set(id, r.ok);
    if (r.ok) { render(); renderOpen(false); }
  } catch { ticketIds.set(id, false); }   // not answered: each refresh asks again, as for an id yardd did not hold
}
/* A headline as text: t-<n> becomes a link as in a body, once yardd says it holds the ticket; nothing else is markup, and #<id> stays text. */
function headHtml(text) {
  const par = String(text || "");
  let out = "", at = 0;
  for (const m of par.matchAll(/(?<![\w\-/#@.])(t-\d+)\b/g)) {
    const [all, ticket] = m;
    out += esc(par.slice(at, m.index)) + (ticketKnown(ticket) ? `<a href="#${esc(state.view)}/t/${esc(ticket)}" data-ticket="${esc(ticket)}">${esc(ticket)}</a>` : esc(ticket));
    at = m.index + all.length;
  }
  return out + esc(par.slice(at));
}

/* ---------- the left column ---------- */
const SR = s => `<span class="sr">${s}</span>`;
const newWork = id => !!state.open && state.open.kind === "new" && state.open.id === id;
function navButton(go, label, n, { cls = "", needs = 0, extra = "", after = "", unseen = false } = {}) {
  const cur = state.view === go;
  return `<button type="button" class="${cls}${needs ? " needs" : ""}${unseen ? " unread" : ""}" data-go="${esc(go)}" ${cur ? 'aria-current="true"' : ""}>
    <span>${extra}${esc(label)}${after}${unseen ? SR(", unread") : ""}</span>${needs ? `<span class="n ask">${needs}${SR(" need you")}</span>` : n !== "" ? `<span class="n">${n}</span>` : ""}</button>`;
}
/* A role's row draws its activity indicator with no words (Amendment 13, "`activity` on a role's row"); its accessible name says the state. */
const roleActivity = r => !r.activity ? "" : `<span class="activity${r.activity === "working" ? " moving" : ""}"><span class="ind" aria-hidden="true"></span>${SR(`, ${r.activity === "working" ? "working" : "has it"}`)}</span>`;
/* The left column is home from 900px (Amendments 22 and 23): Inbox, Channels, Direct, then yard's own places.
   Every row follows one rule (D-279-1): its count is the threads in it that need the owner, and its name is bold while one holds an unread post. */
function renderNav() {
  const d = data.nav;
  if (!d) { $("#nav").innerHTML = `<h1>Yard</h1>${failed("nav")}`; return; }
  const sys = { running: ["ok", "all running"], paused: ["paused", "paused"], trouble: ["trouble", "needs a look"] }[d.system.state] || ["ok", d.system.state];
  const row = (go, name, r, opt = {}) => navButton(go, name, "", { needs: r.needs_you, unseen: rowUnread(r), ...opt });
  $("#nav").innerHTML = `<h1>Yard</h1>${gearButton("top")}<p class="status">${d.merged_today} merged today.</p>
    ${navButton("search", "Search", "", { cls: "search" })}
    ${navButton("inbox", "Inbox", "", { cls: "inbox", needs: d.needs_you, unseen: [...d.works, d.general, ...d.direct].some(rowUnread) })}
    <h2>Channels</h2>
    ${d.works.filter(w => !w.hidden).map(w => row(`w/${w.slug}`, w.name, w)).join("")}
    ${row("general", "General", d.general)}
    <button type="button" class="add" data-go="new-work" ${newWork("work") ? 'aria-current="true"' : ""}>New channel</button>
    <button type="button" class="add" data-go="new-stream" ${newWork("stream") ? 'aria-current="true"' : ""}>New standing channel</button>
    ${hiddenWorks().length ? navButton("hidden", "Hidden channels", hiddenWorks().length, { cls: "hid" }) : ""}
    <h2>Direct</h2>
    ${d.direct.map(r => row(`dm/${r.role}`, nameOf(r.role), r, { cls: "dm", after: roleActivity(r),
      extra: `<i class="dot${r.reading ? " live" : ""}" data-role="${esc(r.role)}"${roleStyle(r.role)} aria-hidden="true"></i>${r.reading ? SR("In a session: ") : ""}` })).join("")}
    <h2>Yard</h2>
    <div class="foot">${navButton("system", "System", sys[1], { cls: "sys", extra: `<i class="dot ${sys[0]}" aria-hidden="true"></i>` })}${gearButton("low")}</div>`;
}
/* Settings is reached from a gear: at the top of home under 900px, at the foot of the left column from 900px (Amendment 13).
   Both are drawn; the stylesheet shows the one for the width. */
const GEAR = '<svg viewBox="0 0 20 20" width="18" height="18" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round" aria-hidden="true"><circle cx="10" cy="10" r="2.6"/><path d="M8.6 2.5h2.8l.4 2.1 1.5.9 2-.8 1.4 2.4-1.6 1.4v1.8l1.6 1.4-1.4 2.4-2-.8-1.5.9-.4 2.1H8.6l-.4-2.1-1.5-.9-2 .8-1.4-2.4 1.6-1.4V8.5L3.3 7.1l1.4-2.4 2 .8 1.5-.9z"/></svg>';
const gearButton = where => `<button type="button" class="gear ${where}" data-go="settings" aria-label="Settings" title="Settings" ${state.view === "settings" ? 'aria-current="true"' : ""}>${GEAR}<span class="gl">Settings</span></button>`;

/* ---------- the thread list ---------- */
const GLYPH = {
  mute: '<svg viewBox="0 0 20 20" width="20" height="20" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M6.2 8.5a3.8 3.8 0 0 1 7.6 0v4l1.7 2H4.5l1.7-2z"/><path d="M8.5 16.5a1.6 1.6 0 0 0 3 0"/><path d="M3 3l14 14"/></svg>'
};
const muteButton = t => `<button type="button" class="ico${t.muted ? " un" : ""}" data-mute="${esc(t.id)}" data-muted="${t.muted}" aria-label="${t.muted ? "Unmute" : "Mute"}" title="${t.muted ? "Unmute" : "Mute: show nothing from this thread unless it asks you something"}">${GLYPH.mute}<span class="mt" aria-hidden="true">Muted</span></button>`;
/* Whether anything is being done (Amendment 13, How activity is drawn): one indicator, then the roles' names in the list's order.
   It moves while any role is working and is still when every one only holds the post. A single object is read as a list of one.
   Its accessible name says each role's state: "Design and Flywheel are working", "Flywheel is working and Surveyor has it". */
function activityHtml(a) {
  const list = a == null ? [] : Array.isArray(a) ? a : [a];
  if (!list.length) return "";
  const names = list.map(x => x.role).join(", "), moving = list.some(x => x.state === "working");
  const working = list.filter(x => x.state === "working").map(x => nameOf(x.role));
  const holding = list.filter(x => x.state !== "working").map(x => nameOf(x.role));
  const said = [working.length ? `${andList(working)} ${working.length > 1 ? "are" : "is"} working` : "",
    holding.length ? `${andList(holding)} ${holding.length > 1 ? "have" : "has"} it` : ""].filter(Boolean).join(" and ");
  return `<span class="activity${moving ? " moving" : ""}"><span class="ind" aria-hidden="true"></span><span aria-hidden="true">${esc(names)}</span>${SR(esc(said))}</span>`;
}
const activityFoot = a => { const h = activityHtml(a); return h ? `<p class="act" id="activity">${h}</p>` : ""; };
function rowWhere(t, inWork) {
  const roleNames = t.members.filter(m => m !== OWNER && m !== "yardd");
  const parts = [];
  if (!inWork) parts.push(placeOf(t));
  if (t.sightings_7d != null) parts.push(t.sightings_7d === 1 ? "Seen once in 7 days" : `Seen ${t.sightings_7d} times in 7 days`);
  else if (roleNames.length > 1) parts.push(`${roleNames.length} roles in the thread`);
  if (state.view === "all" && !t.members.includes(OWNER)) parts.push("not you");
  if (t.state === "closed") parts.push("Done");
  return parts.join(". ");
}
function threadRow(t, inWork) {
  const ask = owed(t), cur = state.open && state.open.kind === "topic" && String(state.open.id) === String(t.id);
  const who = nameOf(t.last_from), asks = ask && t.last_from !== OWNER && t.owes.includes(OWNER) && t.kind === "question" ? " asks" : "";
  return `<div class="trow${t.state === "closed" ? " is-done" : ""}${t.muted ? " is-muted" : ""}" data-row="${esc(t.id)}">
    <button type="button" class="t${ask ? " ask" : ""}${unread(t) ? " unread" : ""}" data-open="topic" data-id="${esc(t.id)}"${cur ? ' aria-current="true"' : ""}>
      ${mark(t.from)}<span class="title">${esc(t.title)}${t.muted ? '<span class="mlabel">muted</span>' : ""}</span><time>${when(t.last_at)}</time>
      ${t.root_text ? `<span class="root">${esc(t.root_text)}</span>` : ""}
      <span class="last">${activityHtml(t.activity) || `${ask ? `<span class="needs-tag">Needs you.</span> ` : ""}${esc(who)}${asks}: ${t.headline ? headHtml(t.headline) : esc(t.last)}`}</span>
      <span class="in">${esc(rowWhere(t, inWork))}${unread(t) ? SR(". New posts") : ""}</span></button>
    ${t.state === "open" ? `<span class="rowacts">${muteButton(t)}</span><button type="button" class="rowmenu" data-rowmenu="${esc(t.id)}" aria-haspopup="dialog">Actions for ${esc(t.title)}</button>${swipeActs(t)}` : ""}</div>`;
}
/* Under 900px a row has no buttons of its own: a swipe uncovers these, and a long press offers both in a sheet, which
   is also how a screen reader reaches them (the "Actions" button, drawn only when it has focus). Hidden from 900px, where the row's hover controls stand. */
const swipeActs = t => `<span class="swipe" aria-hidden="true"><button type="button" class="sw mute" tabindex="-1" data-mute="${esc(t.id)}" data-muted="${t.muted}">${t.muted ? "Unmute" : "Mute"}</button></span>`;
/* Rows that need the owner first, a waiting permission first among them, then the rest, then muted ones under "Muted";
   newest first in each. */
function sortRows(ts) {
  const by = (a, b) => b.last_at - a.last_at;
  const lifted = t => !t.muted || owed(t);
  // A waiting permission card sorts first in Needs you: it expires (Amendment 2026-12-05 (8)).
  const asking = t => t.kind === "permission" && t.state === "open";
  return {
    needs: ts.filter(t => lifted(t) && owed(t)).sort((a, b) => asking(b) - asking(a) || by(a, b)),
    rest: ts.filter(t => lifted(t) && !owed(t)).sort(by),
    muted: ts.filter(t => !lifted(t)).sort(by)
  };
}
const subhead = text => `<header class="sub"><h2>${text}</h2></header>`;
function listHtml() {
  const v = state.view, name = listSource(), d = data[name];
  const newBtn = `<button type="button" class="new" data-go="${esc(v)}/new/thread">New thread</button>`;
  const w = v.startsWith("w/") ? workOf(v.slice(2)) : null;
  const title = v === "inbox" ? "Inbox" : v === "general" ? "General" : v === "all" ? "All threads" : w ? w.name : v.startsWith("w/") ? v.slice(2) : "Threads";
  let h = `<header><h2 id="list-title">${esc(title)}</h2>${newBtn}</header>`;
  if (w && w.kind === "stream") h += `<p class="scope">${w.open} open, kept by ${esc(w.keeper)}. Roles handle these without you. A thread shows under Needs you only when one asks you something.</p>`;
  else if (w) h += `<p class="scope">${esc(w.scope)}</p>`;
  if (v === "all") h += `<p class="scope">Every thread, yours or not, finished channels included. A thread you're not in is read-only until you write in it.</p>`;
  if (!d) return h + failed(name);
  const g = sortRows(listTopics(name, d)), inWork = !!w;
  if (v !== "inbox" && g.needs.length) h += subhead("Needs you");
  // An answer a role recorded in the owner's name that waits to be confirmed needs the owner too; it is confirmed on System.
  const waiting = v === "inbox" && data.nav ? Number(data.nav.pending_answers) || 0 : 0;
  if (waiting) h += `<p class="scope"><a href="#system">${waiting === 1 ? "An answer a role recorded in your name waits" : `${waiting} answers roles recorded in your name wait`} for you to confirm.</a></p>`;
  h += g.needs.map(t => threadRow(t, inWork)).join("");
  if (v === "inbox" && !g.needs.length && !waiting) h += `<p class="empty">Nothing needs you.</p>`;
  if (g.rest.length) h += (v === "inbox" || g.needs.length ? subhead("Yours, nothing needed") : "") + g.rest.map(t => threadRow(t, inWork)).join("");
  if (!d.topics.length && v !== "inbox") h += `<p class="empty">No threads here yet.${w ? ` Start one with New thread, or ${TRIAGE} will place one here when it fits.` : ""}</p>`;
  if (g.muted.length) h += subhead("Muted") + g.muted.map(t => threadRow(t, inWork)).join("");
  return h + listOlderButton(name, d);
}
/* A thread list read with state=closed or state=any pages, 20 to a page, newest first: "Show older" appends the page
   below `next_before`. Polling refreshes only the first page; the older pages held are read again from its cursor down
   to the oldest held, so a thread that moves to the first page, or out of it, is neither dropped nor shown twice. */
const pagedList = name => threadQuery(name) && /[?&]state=(closed|any)(&|$)/.test(name);
const listOlder = { name: null, topics: [], next: undefined, start: undefined };   // start: the first page's cursor the pages held follow on from
const resetListOlder = () => { listOlder.name = null; listOlder.topics = []; listOlder.next = undefined; listOlder.start = undefined; };
const listOlderMark = () => `${listOlder.name}|${listOlder.topics.length}|${listOlder.next}`;   // changes when a press or a sync changes the pages held
function listTopics(name, d) {
  if (listOlder.name !== name || !listOlder.topics.length) return d.topics;
  const onFirst = new Set(d.topics.map(t => String(t.id)));
  return d.topics.concat(listOlder.topics.filter(t => !onFirst.has(String(t.id))));
}
function listOlderButton(name, d) {
  if (!pagedList(name)) return "";
  const next = listOlder.name === name && listOlder.next !== undefined ? listOlder.next : d.next_before;
  return next != null ? `<button type="button" class="btn" data-list-older="${esc(next)}">Show older</button>` : "";
}
async function threadPage(name, before) {
  const paged = `${name}&before=${encodeURIComponent(before)}`;
  const r = await getJSON(source(paged));
  if (!r.ok) throw new Error(`HTTP ${r.status}`);
  const text = await r.text();
  return JSON.parse(FIXTURES ? fixtureThreads(paged, text) : text);
}
async function loadListOlder(before) {
  const name = listSource(), was = listOlderMark();
  try {
    const j = await threadPage(name, before);
    if (listSource() !== name || listOlderMark() !== was) return false;   // the owner moved on, or a sync rebuilt the pages, while it loaded
    if (listOlder.name !== name) { resetListOlder(); listOlder.name = name; }
    if (!listOlder.topics.length) listOlder.start = before;
    const held = new Set(listOlder.topics.map(t => String(t.id)));
    listOlder.topics.push(...j.topics.filter(t => !held.has(String(t.id)))); listOlder.next = j.next_before;
    // A poll that moved the first page while this loaded left threads between its new cursor and the pages held: rebuild from it.
    const first = data[name];
    if (first && String(first.next_before) !== String(listOlder.start)) await syncListOlder();
    return true;
  } catch (e) { toast(`Could not load older threads: ${e.message}`); return false; }
}
async function syncListOlder() {
  const name = listSource(), first = data[name];
  if (listOlder.name !== name || !first || !listOlder.topics.length) return false;
  const held = listOlder.next, was = listOlderMark();
  try {
    const got = [];
    let before = first.next_before, next = before;
    while (before != null) {
      const j = await threadPage(name, before);
      if (listSource() !== name || listOlderMark() !== was) return false;
      got.push(...j.topics); next = before = j.next_before;
      if (held != null && before != null && Number(before) <= Number(held)) break;
    }
    const seen = new Set(first.topics.map(t => String(t.id)));
    const kept = got.filter(t => !seen.has(String(t.id)) && seen.add(String(t.id)));
    const same = listOlder.next === next && JSON.stringify(listOlder.topics) === JSON.stringify(kept);
    listOlder.topics = kept; listOlder.next = next; listOlder.start = first.next_before;
    return !same;
  } catch (e) { errors[name] = e.message; return false; }
}
/* ---------- a channel as a chat (Amendment 2026-12-05 (5), "Inside a channel or a role"; Amendment 2026-12-06 (10)) ----------
   A channel (a piece of work, a stream or General) and a role's page read alike: one entry per thread, open or done, by
   when it started, oldest at the top, with a line for each day. The page opens at the newest; older entries load 30 at a
   time as the owner scrolls up; the box at the foot starts a thread there. From 900px, while a thread is open beside it,
   the same entries stand in the list column. */
const chatView = (view = state.view) => view === "general" || view.startsWith("w/") || view.startsWith("dm/");
const chatOlder = { topics: [], next: undefined, turn: Promise.resolve(), gen: 0, want: null };   // want: the thread whose row a quote press loads back to
const chatTopics = d => (d ? chatOlder.topics.concat(d.topics) : []);
const chatNext = d => (chatOlder.next === undefined ? d.next_before : chatOlder.next);
const withBefore = (name, before) => `${name}${name.includes("?") ? "&" : "?"}before=${encodeURIComponent(before)}`;
async function chatPage(name, before) {
  const n = withBefore(name, before), r = await getJSON(source(n));
  if (!r.ok) throw new Error(`HTTP ${r.status}`);
  let text = await r.text();
  if (FIXTURES && n.startsWith("topics?")) text = fixtureThreads(n, text);
  return JSON.parse(text);
}
/* The older pages have one owner (t-289): every change to them, a poll's re-read or a load of the page before, takes its
   turn, so one runs at a time and each starts from what the one before left. A job resolves to the pages' new
   { topics, next }, or null for no change; what it brings is dropped when the view changed while it ran (gen). True when
   the pages changed. */
function chatTurn(job) {
  const gen = chatOlder.gen;   // the view this job was asked in, not the one current when its turn comes
  const turn = chatOlder.turn.then(async () => {
    if (chatOlder.gen !== gen) return false;
    const got = await job();
    if (!got || chatOlder.gen !== gen) return false;
    const same = chatOlder.next === got.next && JSON.stringify(chatOlder.topics) === JSON.stringify(got.topics);
    chatOlder.topics = got.topics; chatOlder.next = got.next;
    return !same;
  });
  chatOlder.turn = turn.catch(() => {});
  return turn;
}
// A new view starts a new turn: its jobs do not wait behind a load for the view left, whose page is dropped (gen).
const resetChatOlder = () => { chatOlder.topics = []; chatOlder.next = undefined; chatOlder.gen++; chatOlder.want = null; chatOlder.turn = Promise.resolve(); };
/* Older pages are read again on every poll, from the newest page's cursor down to the oldest held: a thread that starts
   shifts the newest page by one, and a reply, close or read in a held thread, here or on another device, changes its
   row without moving any cursor. True when the list changed. */
function syncChatOlder() {
  return chatTurn(async () => {
    const name = listSource(), first = chatView() ? data[name] : null;
    if (!first || !chatOlder.topics.length) return null;
    const held = chatOlder.next;
    try {
      const got = [];
      let before = first.next_before, next = before;
      while (before != null) {
        const j = await chatPage(name, before);
        got.unshift(...j.topics); next = before = j.next_before;
        if (held != null && before != null && Number(before) <= Number(held)) break;
      }
      const onFirst = new Set(first.topics.map(t => t.id));
      return { topics: got.filter(t => !onFirst.has(t.id)), next };
    } catch (e) { errors[name] = e.message; return null; }
  });
}
/* The page before the oldest held: by "Load older threads", by scrolling near the top, or by a quote press loading back.
   A load whose cursor the pages have moved past by its turn, or by the time its page comes, changes nothing, so two
   presses fetch the page once. The list is drawn again when it changed. */
async function loadChatOlder(before) {
  const name = listSource();
  const changed = await chatTurn(async () => {
    const at = () => data[name] && String(chatNext(data[name])) === String(before);
    if (!at()) return null;
    try {
      const j = await chatPage(name, before);
      if (listSource() !== name || !at()) return null;
      // A thread already shown is not shown twice; a page that brings nothing and moves no cursor changes nothing.
      const shown = new Set(chatTopics(data[name]).map(t => String(t.id))), fresh = j.topics.filter(t => !shown.has(String(t.id)));
      if (!fresh.length && String(j.next_before) === String(before)) return null;
      return { topics: fresh.concat(chatOlder.topics), next: j.next_before };
    } catch (err) { toast(`Could not load older threads: ${err.message}`); return null; }
  });
  if (changed) { render(); if (!state.open) renderPane(); }
  return changed;
}
/* A quote press in a chat's thread loads older pages until that thread's row is among them, so the list beside it, and
   Back, show it. While the list has not loaded, the row stays wanted and the next poll loads back to it. */
async function loadBackTo() {
  const view = state.view;
  while (chatOlder.want != null && state.view === view) {
    const first = data[listSource()];
    if (!first) return;
    if (chatTopics(first).some(t => String(t.id) === chatOlder.want)) break;
    const next = chatNext(first);
    if (next == null) break;
    // A load that changed nothing while the cursor stands still failed or found nothing: stop rather than ask again.
    if (!await loadChatOlder(next) && String(chatNext(data[listSource()] || {})) === String(next)) break;
  }
  if (state.view === view) chatOlder.want = null;
}
/* Root texts the owner asked to see whole ("Show more"): the thread's own read holds it. */
const wholeRoots = new Set();
const rootText = t => { const v = wholeRoots.has(String(t.id)) && data[`topics/${t.id}`]; return v && v.posts.length ? { text: v.posts[0].text, more: false } : { text: t.root_text, more: t.root_more }; };
/* One entry: who started it and when, a "needs you" tag or "Done" beside the name, the root's text, cut at 600 bytes with
   "Show more", then one line of the replies: how many, the marks of up to three roles that replied, latest first, and
   the time of the last; bold with a dot while it holds unread posts. A thread with no reply has no such line. A done
   entry is dimmed and never unread or tagged. The root is Markdown, as a post is, so it stands outside the entry's button
   (a button holds no block or link); a press on it that is not on a link opens the thread (the click listener). A cut
   root ends where markdown-it ends it, with no "…": Show more is the cue. */
function entryHtml(t) {
  const done = t.state !== "open", ask = !done && owed(t), fresh = !done && unread(t);
  const cur = state.open && state.open.kind === "topic" && String(state.open.id) === String(t.id);
  const tag = done ? `<span class="etag done">Done</span>` : ask ? `<span class="etag ask">needs you</span>` : "";
  const root = rootText(t), wholeShown = wholeRoots.has(String(t.id)) && !root.more && t.root_more;
  const seen = t.sightings_7d == null ? "" : `<span class="eseen">${t.sightings_7d === 1 ? "Seen once in 7 days" : `Seen ${t.sightings_7d} times in 7 days`}</span>`;
  const act = done ? "" : activityHtml(t.activity);
  const replies = t.replies > 0 ? `<span class="rl${fresh ? " new" : ""}">${(t.repliers || []).map(r => mark(r, true)).join("")}<span class="rn">${plural(t.replies, "reply", "replies")}</span> <span class="rt">last ${esc(when(t.last_at))}</span>${fresh ? `<i class="udot" aria-hidden="true"></i>${SR(". New replies")}` : ""}</span>` : "";
  const alone = fresh && !replies ? `<i class="udot" aria-hidden="true"></i>${SR(". New")}` : "";
  return `<div class="trow entry${done ? " is-done" : ""}${t.muted ? " is-muted" : ""}" data-row="${esc(t.id)}">
    <div class="ew${cur ? " cur" : ""}" data-entry="${esc(t.id)}">${mark(t.from)}<div class="eb">
      <button type="button" class="t e${ask ? " ask" : ""}${fresh ? " unread" : ""}" data-open="topic" data-id="${esc(t.id)}"${cur ? ' aria-current="true"' : ""}><span class="eh"><b>${esc(nameOf(t.from))}</b> <time>${esc(when(t.at))}</time>${tag}${t.muted ? '<span class="mlabel">muted</span>' : ""}${alone}</span></button>
      ${mdHtml(root.text, null, "etext")}${seen}${replies}${act ? `<span class="eact">${act}</span>` : ""}</div></div>
    ${root.more || wholeShown ? `<button type="button" class="showmore" data-whole="${esc(t.id)}" aria-expanded="${wholeShown}">${wholeShown ? "Show less" : "Show more"}</button>` : ""}
    ${done ? "" : `<span class="rowacts">${muteButton(t)}</span><button type="button" class="rowmenu" data-rowmenu="${esc(t.id)}" aria-haspopup="dialog">Actions for ${esc(t.title)}</button>${swipeActs(t)}`}</div>`;
}
/* The entries with their day lines, "Load older threads" above them while older ones remain. */
function chatEntriesHtml(d) {
  const ts = chatTopics(d), next = chatNext(d), v = state.view;
  let h = next != null ? `<button type="button" class="btn older" data-chat-older="${esc(next)}">Load older threads</button>` : "", prev = null;
  for (const t of ts) {
    if (!prev || dayKey(t.at) !== dayKey(prev.at)) h += `<p class="day" role="separator">${esc(dayLabel(t.at))}</p>`;
    h += entryHtml(t);
    prev = t;
  }
  if (!ts.length) h += v.startsWith("dm/") ? `<p class="empty">Nothing between you and ${esc(v.slice(3))} yet.</p>`
    : `<p class="empty">No threads here yet.${v.startsWith("w/") ? ` Start one below, or ${TRIAGE} will place one here when it fits.` : ""}</p>`;
  return h + (v.startsWith("dm/") ? activityFoot(d.activity) : "");
}
function chatTitle() {
  const v = state.view, w = v.startsWith("w/") ? workOf(v.slice(2)) : null;
  return v.startsWith("dm/") ? nameOf(v.slice(3)) : v === "general" ? "General" : w ? w.name : v.slice(2);
}
function chatLine() {
  const v = state.view, w = v.startsWith("w/") ? workOf(v.slice(2)) : null;
  if (v.startsWith("dm/")) return `Just you and this role. For anything about a channel, a thread there keeps the others in. <a href="#${esc(v)}/r/${esc(v.slice(3))}">Status sheet</a>`;
  if (w && w.kind === "stream") return `${w.open} open, kept by ${esc(w.keeper)}. Roles handle these without you. A thread shows under Needs you only when one asks you something.`;
  return w ? esc(w.scope) : v === "general" ? "Threads that belong to no channel." : "";
}
/* The pane: the channel's name and line, the new-replies button, the entries, then the box. */
const newRepliesButton = () => `<button type="button" class="new nr" data-unread-step hidden>Threads with new replies</button>`;
/* A piece of work or a stream can be hidden: More holds Hide, and a hidden channel's header offers "Show in sidebar". */
function hideTool() {
  const v = state.view, w = v.startsWith("w/") ? workOf(v.slice(2)) : null;
  if (!w) return "";
  return w.hidden ? `<button type="button" class="new" data-hide="${esc(w.slug)}" data-hide-to="false">Show in sidebar</button>`
    : `<button type="button" class="ico dots" data-chanmore="${esc(w.slug)}" aria-haspopup="dialog" aria-label="More" title="More"><span aria-hidden="true">⋯</span></button>`;
}
const chanSheet = slug => { const w = workOf(slug); if (w) actionSheet(w.name, `<button type="button" class="new" data-hide="${esc(w.slug)}" data-hide-to="true">Hide</button>`); };
const chatHead = () => `<header><div><h2>${esc(chatTitle())}</h2><p class="where">${chatLine()}</p></div><div class="chattools">${newRepliesButton()}<button type="button" class="new" data-go="${esc(state.view)}/new/thread">New thread</button>${hideTool()}</div></header>`;
function chatHtml(d) {
  return `${chatHead()}<div class="posts chat" id="chat-posts">${chatEntriesHtml(d)}</div>${composerHtml(composerCtx())}`;
}
/* The list column's form, beside an open thread from 900px. */
function chatListHtml() {
  const v = state.view, name = listSource(), d = data[name];
  let h = `<header><h2 id="list-title">${esc(chatTitle())}</h2><button type="button" class="new" data-go="${esc(v)}/new/thread">New thread</button></header>`;
  const line = chatLine();
  if (line) h += `<p class="scope">${line}</p>`;
  return h + (d ? `<div class="chat">${chatEntriesHtml(d)}</div>` : failed(name));
}
const chatPosts = () => document.querySelector("#thread #chat-posts");
/* The region between the pinned header and the box in which the chat's entries show. */
function chatWindow(posts) {
  const box = scrollBox(posts), page = box === document.scrollingElement;
  const foot = document.querySelector("#thread .composer"), head = document.querySelector("#thread > header");
  let top = page ? 0 : box.getBoundingClientRect().top, bottom = page ? window.innerHeight : box.getBoundingClientRect().bottom;
  if (page && head) top = Math.max(top, head.getBoundingClientRect().bottom);
  if (foot) bottom = Math.min(bottom, foot.getBoundingClientRect().top);
  return { box, top, bottom };
}
/* Unread entries not on screen, each with where it stands: above the window (-1) or below it (1). */
function unreadOff() {
  const posts = chatPosts();
  if (state.open || !chatView() || !posts || !canMeasure() || !posts.getClientRects().length) return [];
  const w = chatWindow(posts);
  return [...posts.querySelectorAll(".trow")].filter(e => e.querySelector(".t.unread")).map(e => {
    const r = e.getBoundingClientRect();
    return { e, side: r.bottom <= w.top + 1 ? -1 : r.top >= w.bottom - 1 ? 1 : 0 };
  }).filter(x => x.side);
}
/* "<n> threads with new replies", while any unread entry is off screen. */
function syncNewReplies() {
  const b = document.querySelector("#thread [data-unread-step]");
  if (!b) return;
  const n = unreadOff().length;
  b.hidden = !n;
  b.textContent = n ? `${n} ${n === 1 ? "thread" : "threads"} with new replies` : "Threads with new replies";
}
/* Steps to each in turn: the nearest above the screen first (the page opens at the newest), then the nearest below. Going to
   an entry does not read it, so the entries gone to in this round are remembered and passed over; when none is left, the
   round starts again. */
const stepped = { view: null, ids: new Set() };
function stepNewReplies() {
  const off = unreadOff();
  if (stepped.view !== state.view) { stepped.view = state.view; stepped.ids = new Set(); }
  const pick = () => {
    const left = off.filter(x => !stepped.ids.has(x.e.dataset.row)), above = left.filter(x => x.side < 0), below = left.filter(x => x.side > 0);
    return above.length ? above[above.length - 1] : below[0];
  };
  let to = pick();
  if (!to && off.length) { stepped.ids = new Set(); to = pick(); }
  if (!to) { syncNewReplies(); return; }
  stepped.ids.add(to.e.dataset.row);
  to.e.scrollIntoView({ block: "center" });
  const b = to.e.querySelector(".t");
  if (b) b.focus({ preventScroll: true });
  syncNewReplies();
}
/* Near the top of a chat, the page before is loaded; the first entry on screen stays where it stood (renderPane). */
const NEAR_TOP = 240;
function olderOnScroll() {
  if (!chatView() || !canMeasure()) return;
  // Beside an open thread (from 900px) the entries stand in the list column, which scrolls itself.
  const list = state.open ? (wide() ? $("#list") : null) : null, posts = state.open ? list && $("#list .chat") : chatPosts();
  if (!posts || !posts.getClientRects().length) return;
  const d = data[listSource()], next = d && chatNext(d);
  if (next == null) return;
  const first = posts.querySelector(".trow, .empty");
  let fromTop;
  if (list) fromTop = first ? list.getBoundingClientRect().top - first.getBoundingClientRect().top : list.scrollTop;
  else { const w = chatWindow(posts); fromTop = first ? w.top - first.getBoundingClientRect().top : w.box.scrollTop; }
  if (fromTop <= NEAR_TOP) loadChatOlder(next);
}
const afterChat = () => { syncNewReplies(); olderOnScroll(); };

/* ---------- rendering ---------- */
/* A rewrite of the list destroys the node the browser anchors the scroll to. Note the first row on screen before it, and put it back after. */
const rowKey = r => `${r.dataset.id ?? ""}|${r.textContent}`;
const listRows = () => [...document.querySelectorAll(chatView() && !state.open ? "#thread #chat-posts .t" : "#list .t")];
function anchorRow(box) {
  const top = box.getBoundingClientRect ? box.getBoundingClientRect().top : 0, rows = listRows();
  const i = rows.findIndex(r => r.getBoundingClientRect().bottom > top);
  if (i < 0) return null;
  const key = rowKey(rows[i]), id = rows[i].dataset.id, kin = rows.filter(r => r.dataset.id === id);
  return { key, nth: rows.slice(0, i).filter(r => rowKey(r) === key).length, top: rows[i].getBoundingClientRect().top, id, idNth: kin.indexOf(rows[i]), idCount: kin.length };
}
function holdRow(box, a) {
  const rows = listRows();
  let r = rows.filter(x => rowKey(x) === a.key)[a.nth];
  if (!r) { const kin = rows.filter(x => x.dataset.id === a.id); if (kin.length === a.idCount) r = kin[a.idNth]; }
  if (r) box.scrollTop += r.getBoundingClientRect().top - a.top;
}
/* Keyboard focus survives a rewrite: before one, the selector of the focused element when it sits in a region about to be rewritten; after, focus the match. */
function focusKey(regions) {
  const a = document.activeElement;
  if (!a || !a.dataset || !regions.some(r => r.contains(a))) return null;
  const q = v => String(v).replace(/["\\]/g, "\\$&");
  let sel = Object.entries(a.dataset).map(([k, v]) => k === "older" ? "[data-older]" : k === "chatOlder" ? "[data-chat-older]" : k === "listOlder" ? "[data-list-older]" : `[data-${k.replace(/[A-Z]/g, c => "-" + c.toLowerCase())}="${q(v)}"]`).join("");   // "Show older" and "Load older threads" carry the next cursor, which changes
  const href = a.getAttribute && a.getAttribute("href");
  if (href) sel += `[href="${q(href)}"]`;
  return sel || null;
}
function restoreFocus(sel, regions) {
  const n = sel && regions.map(r => r.querySelector(sel)).find(Boolean);
  if (n) n.focus({ preventScroll: true });
}
const wide = () => !!(window.matchMedia && window.matchMedia("(min-width: 900px)").matches);
const touch = () => !!(window.matchMedia && window.matchMedia("(pointer: coarse)").matches);
const pane = () => state.view === "system" || state.view === "settings" || state.view === "hidden" || chatView();   // System, Settings, and a channel or a role's page, span both right columns
/* ---------- the columns' widths, from 900px (Amendment 2026-12-07 (20), "The thread beside its channel"; Amendment
   2026-12-09 (23), "Two cards") ----------
   With no thread open a channel fills the window beside the left column. A thread opens as a second card beside its
   channel, 560px wide at first, and the channel takes the rest. Each boundary is a handle 8px wide that drags, or moves by
   16px with the arrow keys, within its limits: the left column 180px to 340px; the thread at least 460px and never so wide
   that the channel is under 320px. Each width is the device's, kept in local storage. When the left column, 320px of
   channel and 460px of thread do not fit, the thread covers the channel. Expand shows the thread by itself (state.solo). */
const HANDLE = 8, STEP = 16, CHANNEL_MIN = 320;
const NAV_W = { min: 180, max: 340, first: 216, key: "yard.width.nav" };
const THREAD_W = { min: 460, first: 560, key: "yard.width.thread" };
const clampTo = (n, lo, hi) => Math.max(lo, Math.min(hi, n));
const keptWidth = w => { const n = Number(store.get(w.key)); return Number.isFinite(n) && n > 0 ? n : w.first; };
const appWidth = () => Number((document.documentElement || {}).clientWidth) || Number(window.innerWidth) || 0;   // 0: not known (the stub page)
const navWidth = () => clampTo(keptWidth(NAV_W), NAV_W.min, NAV_W.max);
const threadMax = () => appWidth() ? Math.max(THREAD_W.min, appWidth() - navWidth() - 2 * HANDLE - CHANNEL_MIN) : Infinity;
const threadWidth = () => clampTo(keptWidth(THREAD_W), THREAD_W.min, threadMax());
const fitsBeside = () => !appWidth() || appWidth() >= navWidth() + 2 * HANDLE + CHANNEL_MIN + THREAD_W.min;
/* "two": a channel and its thread side by side; "cover": the thread over the channel; "solo": the thread by itself; "". */
function layout() {
  if (!state.open) return "";
  if (state.solo && state.open.kind === "topic") return "solo";
  return chatView() ? (fitsBeside() ? "two" : "cover") : "";
}
const setVar = (el, name, v) => { if (el.style && typeof el.style.setProperty === "function") el.style.setProperty(name, v); };
function sepValues(h, now, min, max) {
  h.setAttribute("aria-valuenow", String(Math.round(now)));
  h.setAttribute("aria-valuemin", String(Math.round(min)));
  h.setAttribute("aria-valuemax", String(Math.round(max === Infinity ? now : max)));
}
function syncWidths() {
  const app = $("#app"), lay = layout(), hn = $("#h-nav"), ht = $("#h-thread");
  app.dataset.layout = lay;
  setVar(app, "--nav-w", `${navWidth()}px`);
  setVar(app, "--thread-w", `${threadWidth()}px`);
  sepValues(hn, navWidth(), NAV_W.min, NAV_W.max);
  sepValues(ht, threadWidth(), THREAD_W.min, threadMax());
  ht.hidden = lay !== "two";
}
/* Sets the width a handle bounds, within its limits, keeps it on the device and lays the columns out again. */
function setWidth(id, px) {
  const nav = id === "h-nav", w = nav ? NAV_W : THREAD_W;
  const v = Math.round(nav ? clampTo(px, NAV_W.min, NAV_W.max) : clampTo(px, THREAD_W.min, threadMax()));
  store.set(w.key, String(v));
  syncWidths();
  syncLock();
}
/* A handle's keys: the arrows move the boundary by 16px, Home and End take it to its least and greatest width. True when
   the key was the handle's. The thread's handle is on its left edge, so moving it left widens the thread. */
function handleKey(h, e) {
  const nav = h.id === "h-nav", now = nav ? navWidth() : threadWidth();
  const min = nav ? NAV_W.min : THREAD_W.min, max = nav ? NAV_W.max : threadMax();
  const by = { ArrowRight: nav ? STEP : -STEP, ArrowLeft: nav ? -STEP : STEP }[e.key];
  const to = by != null ? now + by : e.key === "Home" ? min : e.key === "End" ? max : null;
  if (to == null || to === Infinity) return false;
  e.preventDefault();
  setWidth(h.id, to);
  return true;
}
let drag = null;   // the handle being dragged: { id, pointer }
document.addEventListener("pointerdown", e => {
  const h = e.target && e.target.closest && e.target.closest(".handle");
  if (!h || e.button !== 0) return;
  e.preventDefault();
  drag = { id: h.id, pointer: e.pointerId };
  try { h.setPointerCapture(e.pointerId); } catch { /* a pointer the browser no longer tracks: the moves still reach the page */ }
  h.classList.add("drag"); document.body.classList.add("resizing");
  h.focus({ preventScroll: true });
});
document.addEventListener("pointermove", e => {
  if (!drag || e.pointerId !== drag.pointer) return;
  const app = $("#app").getBoundingClientRect();
  setWidth(drag.id, drag.id === "h-nav" ? e.clientX - app.left - HANDLE / 2 : app.right - e.clientX - HANDLE / 2);
});
const endDrag = e => {
  if (!drag || e.pointerId !== drag.pointer) return;
  const h = $(`#${drag.id}`);
  h.classList.remove("drag"); document.body.classList.remove("resizing");
  drag = null;
};
document.addEventListener("pointerup", endDrag);
document.addEventListener("pointercancel", endDrag);
function render() {
  const regions = [$("#nav"), $("#list")], key = focusKey(regions);
  markSeen();
  renderNav();
  const n = data.nav ? data.nav.needs_you : 0;
  document.title = n ? `(${n}) Yard` : "Yard";
  $("#app").dataset.view = pane() && !state.open ? "pane" : "threads";
  syncWidths();
  if (!pane() || (chatView() && state.open)) {   // a chat stands in the list column beside its open thread
    const list = $("#list"), first = list.dataset.view !== state.view;
    const box = wide() ? list : document.scrollingElement, held = !first && box && box.scrollTop > 0 ? anchorRow(box) : null;
    if (state.view === "search") renderSearch(list, first);
    else list.innerHTML = chatView() ? chatListHtml() : listHtml();
    list.dataset.view = state.view;
    if (held) holdRow(box, held);
    else if (first && chatView() && wide()) list.scrollTop = list.scrollHeight;   // it opens at the newest
  } else {
    $("#list").dataset.view = "";
    if (!state.open) renderPane();
  }
  restoreFocus(key, regions);
}
/* System and a chat have no list: they take the list and thread columns together. */
/* A passkey's name being typed in Settings survives a poll that redraws the pane. */
function pkDraft(col) {
  const t = col.querySelector("#pk-label"), b = col.querySelector("[data-pk-rename]");
  return t && b ? { id: b.dataset.pkRename, text: t.value, was: t.dataset.was } : null;
}
function pkDraftBack(col, draft) {
  const t = col.querySelector("#pk-label"), b = col.querySelector("[data-pk-rename]");
  if (draft && t && b && b.dataset.pkRename === draft.id && draft.text !== draft.was) t.value = draft.text;
}
function renderPane() {
  const name = listSource(), d = data[name], col = $("#thread");
  const chat = chatView(), posts = col.querySelector("#chat-posts"), skey = `chat:${state.view}`;
  const was = chat ? standBefore(skey) : null;
  if (d && chat && col.dataset.pane === state.view && posts) {   // a poll redraws the header, the entries and the composer's parts, never the box
    const key = focusKey([col]);
    col.querySelector("header").outerHTML = chatHead();
    posts.innerHTML = chatEntriesHtml(d);
    syncComposer();
    restoreFocus(key, [col]);
    standAfter(skey, chatSnap(d), was);
    afterChat();
    return;
  }
  const held = focusKey([col]);   // a rewrite of the pane (System's poll) keeps keyboard focus on the same control
  const draft = pkDraft(col);
  col.dataset.pane = d && chat ? state.view : ""; col.dataset.topic = "";
  col.innerHTML = !d ? failed(name) : state.view === "system" ? `<div class="screen">${systemHtml(d)}</div>` : state.view === "settings" ? `<div class="screen settings">${settingsHtml(d)}</div>` : state.view === "hidden" ? `<div class="screen settings">${hiddenHtml()}</div>` : chatHtml(d);
  pkDraftBack(col, draft);
  restoreFocus(held, [col]);
  fitBox();
  if (d && chat) { standAfter(skey, chatSnap(d), was); afterChat(); }
}
/* ---------- where the thread stands ----------
   A thread, and a Direct page, opens at its newest post. While the newest post is in view a new one is scrolled to; when
   the owner has scrolled up nothing moves, and "New messages" at the foot goes to the newest (Amendment 2026-12-05 (2)).
   `stand.key` names what is on screen ("topic:<id>" or "dm:<view>"), `seen` the newest post id drawn in each thread on it,
   `behind` whether a newer post arrived while the owner was scrolled up. A Direct page's posts are its threads, the newest
   last; it pages by when a thread started, so a thread "Show older" brings in may hold a post newer than any shown. A post
   arrived when a thread already seen holds a newer one, or a thread not seen before is on the newest page (it just started),
   never because an older page was loaded. A snapshot maps a thread's id to { last, first }: its newest post id, and
   whether it is on the newest page. */
const stand = { key: null, seen: new Map(), behind: false };
const topicSnap = t => new Map([[String(t.id), { last: Math.max(Number(t.last_id) || 0, ...t.posts.map(p => Number(p.id) || 0)), first: true }]]);
const chatSnap = d => new Map([...chatOlder.topics.map(t => [t, false]), ...d.topics.map(t => [t, true])].map(([t, first]) => [String(t.id), { last: Number(t.last_id) || 0, first }]));
const arrived = (seen, snap) => [...snap].some(([id, r]) => seen.has(id) ? r.last > seen.get(id).last : r.first);
const standPosts = () => document.querySelector("#thread #posts, #thread #chat-posts");
const canMeasure = () => typeof window.getComputedStyle === "function" && !!document.scrollingElement;
/* The element that scrolls the posts: the posts box from 900px, the page under it. */
function scrollBox(el) {
  for (let e = el; e && e !== document.body && e !== document.documentElement; e = e.parentElement) {
    const s = window.getComputedStyle(e).overflowY;
    if ((s === "auto" || s === "scroll") && e.scrollHeight > e.clientHeight) return e;
  }
  return document.scrollingElement;
}
/* True when the newest post's end shows between the box's top (below a sticky header) and the composer: a long post whose
   top alone shows is not in view, so a reply that arrives while the owner reads it moves nothing. */
function newestInView(posts) {
  const items = posts.querySelectorAll('[id^="post-"], .trow'), last = items[items.length - 1];
  if (!last) return true;
  const box = scrollBox(posts), page = box === document.scrollingElement;
  const r = last.getBoundingClientRect(), foot = document.querySelector("#thread .composer, #thread > .archbar"), head = document.querySelector("#thread > header");
  let top = page ? 0 : box.getBoundingClientRect().top, bottom = page ? window.innerHeight : box.getBoundingClientRect().bottom;
  if (page && head) top = Math.max(top, head.getBoundingClientRect().bottom);
  if (foot) bottom = Math.min(bottom, foot.getBoundingClientRect().top);
  return r.bottom > top + 1 && r.bottom <= bottom + 2;
}
function toNewest() {
  const posts = standPosts();
  if (posts && canMeasure()) { const box = scrollBox(posts); box.scrollTop = box.scrollHeight; }
  stand.behind = false; syncNewButton();
}
function syncNewButton() { const b = document.querySelector("#thread [data-newest]"); if (b) b.hidden = !stand.behind; }
const newButton = () => `<button type="button" class="newmsg" data-newest hidden>New messages</button>`;
/* The bar's shadow shows once the thread is scrolled from its top (Amendment 2026-12-07 (19)). */
function syncBar() {
  const head = document.querySelector("#thread > header.one"), posts = standPosts();
  if (!head || !posts || !canMeasure()) return;
  head.classList.toggle("scrolled", scrollBox(posts).scrollTop > 0);
}
const openTopicId = () => state.open && state.open.kind === "topic" ? String(state.open.id) : null;
/* The whole title, wrapped, in a panel under the bar: the bar is redrawn, keeping focus on its title. */
function showFull(on) {
  state.full = on ? openTopicId() : null;
  const t = data[`topics/${openTopicId()}`], head = document.querySelector("#thread > header.one");
  if (!t || !head) return;
  const key = focusKey([head]);
  head.outerHTML = threadHead(t, BACK);
  restoreFocus(key, [$("#thread")]);
  syncBar();
}
/* The first post (or Direct row) on screen, by its id and where its top sits: a redraw that adds, drops or grows a row above
   it moves the offset, so the owner's place is kept by putting this row back where it was, as the list does (holdRow). */
const standItems = posts => [...posts.querySelectorAll('[id^="post-"], .trow')];
const itemKey = e => e.id || `row-${e.dataset.row}`;
function firstShown(posts, box) {
  const top = box === document.scrollingElement ? 0 : box.getBoundingClientRect().top, head = document.querySelector("#thread > header");
  const edge = box === document.scrollingElement && head ? Math.max(top, head.getBoundingClientRect().bottom) : top;
  const e = standItems(posts).find(x => x.getBoundingClientRect().bottom > edge + 1);
  return e ? { key: itemKey(e), at: e.getBoundingClientRect().top } : null;
}
/* Before a redraw: whether the newest post is in view and where the box stands, when the same posts are on screen. */
function standBefore(key) {
  const posts = standPosts();
  if (stand.key !== key || !posts || !canMeasure()) return null;
  const box = scrollBox(posts);
  return { inView: newestInView(posts), box, top: box.scrollTop, row: firstShown(posts, box) };
}
/* After a redraw: a first drawing goes to the newest post; a newer post follows the owner or shows "New messages"; else
   the first row on screen stays where it stood. Nothing is measured while the posts are not shown (the phone's thread before it covers the list). */
function standAfter(key, snap, was) {
  const posts = standPosts();
  if (!posts || !canMeasure() || !posts.getClientRects().length) return;
  if (stand.key !== key) { stand.key = key; stand.seen = snap; toNewest(); return; }
  const newer = arrived(stand.seen, snap);
  for (const [id, r] of snap) { const o = stand.seen.get(id); if (!o || r.last > o.last) stand.seen.set(id, r); }
  if (newer && (!was || was.inView)) { toNewest(); return; }
  if (newer) stand.behind = true;
  if (was) {
    const box = scrollBox(posts), row = was.row && standItems(posts).find(e => itemKey(e) === was.row.key);
    box.scrollTop = was.top;
    if (row) box.scrollTop += row.getBoundingClientRect().top - was.row.at;
  }
  syncNewButton();
}
document.addEventListener("scroll", e => {   // the owner scrolled down to the newest post: the button has done its work
  if (state.menu && !(e && e.target && e.target.closest && e.target.closest("#pmenu"))) closeMenu(false);   // scrolling the thread closes a post's menu
  if (state.full != null) showFull(false);   // scrolling closes the whole title
  syncBar();
  if (quoting) placeQuote();   // Quote follows its selection
  const posts = standPosts();
  if (stand.behind && posts && canMeasure() && newestInView(posts)) { stand.behind = false; syncNewButton(); }
  if (chatPosts()) afterChat();   // the new-replies count, and older entries near the top
  else olderOnScroll();           // beside an open thread, the list column's entries
}, true);
/* The phone's thread covers the list, so the page must not scroll under it and the covered columns are inert. */
function syncLock() {
  const covered = !!state.open && !wide();
  document.body.classList.toggle("open", !!state.open);
  $("#nav").inert = covered; $("#list").inert = covered || (!!state.open && ["cover", "solo"].includes(layout()));
}
window.addEventListener("resize", () => { closeMenu(false); syncWidths(); syncLock(); fitBox(); });
/* The reply box grows with its text from two lines to eight, then scrolls, in a thread, a new thread and Direct
   (Amendment 2026-12-05 (2)): app.css holds the two bounds as its min and max height. The posts above stay scrolled to
   where they were as it grows. Called whenever the box's text changes or the box is drawn. */
/* A classic scrollbar takes its width from the posts' content box, not from the header's or the box's. The column's right
   padding gives that width back, so the posts end where the header does (Amendment 2026-12-07 (18)); overlay scrollbars
   measure 0. app.css reads it as --sb. */
function syncScrollbar() {
  if (!canMeasure()) return;
  for (const p of document.querySelectorAll("#thread > .posts")) p.style.setProperty("--sb", `${p.offsetWidth - p.clientWidth}px`);
}
function fitBox() {
  syncScrollbar();
  const ta = $("#thread #reply-text");
  if (!ta || !canMeasure() || !ta.getClientRects().length) return;
  const posts = standPosts(), box = posts ? scrollBox(posts) : null, top = box ? box.scrollTop : 0;
  const cs = window.getComputedStyle(ta), border = parseFloat(cs.borderTopWidth) + parseFloat(cs.borderBottomWidth);
  ta.style.height = "auto";
  ta.style.height = `${ta.scrollHeight + border}px`;
  if (box) box.scrollTop = top;
}
/* The row index after a j/k step from i of n rows; from no row, j goes to the first and k to the last. */
const step = (n, i, dir) => !n ? -1 : i < 0 ? (dir > 0 ? 0 : n - 1) : Math.max(0, Math.min(n - 1, i + dir));

/* ---------- the open thread ---------- */
/* A question's answer: its post, the option it chose when its text starts "<key>." or "<key>," for an option's key, and
   what it says after that prefix (and after the option's label, on the prefix's line), which shows under the folded
   card as a note does. An answer in words matches no option (D-390-1). */
function answerOf(p, ctx) {
  const ans = p.answered != null ? ctx.posts.find(x => x.id === p.answered) : null;
  if (!ans) return null;
  const text = String(ans.text || "");
  // The option whose key opens the text, longest key first; a key is any string yard post took.
  let opt = null, m = null;
  for (const o of [...p.question.options].sort((a, b) => String(b.key).length - String(a.key).length)) {
    const k = String(o.key), at = text.length - text.trimStart().length;
    if (!k || !text.startsWith(k, at)) continue;
    const d = /^\s*([.,])/.exec(text.slice(at + k.length));
    if (d) { opt = o; m = { len: at + k.length + d[0].length, mark: d[1] }; break; }
  }
  if (!opt) return { ans, opt: null, note: "" };
  let rest = text.slice(m.len).replace(/^[ \t]+/, "");
  // Only the console's own "<key>. <label>" carries the label; after a comma the words are the writer's.
  if (m.mark === "." && firstLine(rest).trim() === String(opt.label).trim()) rest = rest.slice(firstLine(rest).length);
  return { ans, opt, note: rest.trim() };
}
/* The answer posts a thread does not draw: each matched an option and shows on its question's card. */
const foldedAnswers = ctx => new Set(ctx.posts.filter(p => p.question).map(p => answerOf(p, ctx)).filter(a => a && a.opt).map(a => a.ans.id));
/* A recommendation drawn on its option leaves off a leading "<key>." that names it. */
function recText(rec, key) {
  const t = String(rec == null ? "" : rec).trimStart();
  return t.startsWith(`${key}.`) ? t.slice(key.length + 1).trimStart() : t;
}
/* One option: its key in a small filled square and its label as a heading; under it, inset, the recommendation when it is
   the recommended one, then its prose. An option with body draws body only; an older one draws its for, then its against
   lines, as plain paragraphs with no label. */
function optionHtml(o, p, ctx, a) {
  const chosen = !!a && !!a.opt && a.opt.key === o.key;
  const rec = o.recommended ? labelled(`<b>${esc(nameOf(p.sender))} recommends this.</b>`, recText(p.question.recommendation, o.key), ctx.ids, "rec") : "";
  const paras = Array.isArray(o.body) && o.body.length ? o.body : [...(o.for || []), ...(o.against || [])];
  return `<div class="opt${chosen ? " chosen" : ""}"><p class="oh"><span class="k">${esc(o.key)}</span><b>${esc(o.label)}</b>${chosen ? `<span class="chose">${a.ans.sender === OWNER ? "Your answer" : `${esc(nameOf(a.ans.sender))}'s answer`}</span>` : ""}</p>
      <div class="ob">${rec}${paras.map(x => mdHtml(x, ctx.ids)).join("")}</div></div>`;
}
/* A question's card, under the asking post: the question in bold, the context, each option with the recommendation on the
   recommended one, then the answer buttons while the owner owes it (console-api.md Amendment 20). Edged in yellow only
   while owed. Answered, it folds to one row: a tick, the question, the option chosen in a green chip, and Show, which
   unfolds it and becomes Hide; the answer's own post is not drawn, and a note given with it shows under the row. The
   writer's mark, name and time are the post's, above the card. */
function questionHtml(p, t, ctx) {
  const q = p.question, a = answerOf(p, ctx), answered = p.answered != null;
  const toOwner = p.kind === "question" && p.to === OWNER, addressee = p.to || "a role";
  const note = a && a.note ? mdHtml(a.note, ctx.ids, "qnote") : "";
  const aria = `Question for ${toOwner ? "you" : esc(addressee)}${answered ? ", answered" : ""}`;
  const toggle = open => `<button type="button" class="qshow" data-unfold="${esc(p.id)}" aria-expanded="${open}">${open ? "Hide" : "Show"}</button>`;
  const hit = a && a.opt && state.marked && String(state.marked.id) === String(a.ans.id) && Date.now() < state.marked.until ? " marked" : "";   // a link to the answer post marks this card
  if (answered && !state.unfolded.has(p.id)) {
    const chip = a && a.opt ? `<span class="qchip">${esc(a.opt.key)}. ${esc(a.opt.label)}</span>` : "";
    return `<section class="question done folded${hit}" aria-label="${aria}"${a && a.opt ? ` data-answer="${esc(a.ans.id)}"` : ""}><div class="qrow"><span class="qtick" role="img" aria-label="Answered"><svg viewBox="0 0 16 16" width="16" height="16" aria-hidden="true"><path d="M3.5 8.4l3 3 6-6.6"/></svg></span><p class="head">${headHtml(headOf(p))}</p>${chip}${toggle(false)}</div>${note}</section>`;
  }
  const ans = a && a.ans;
  const label = ans ? `${ans.sender === OWNER ? "You answered" : `${esc(nameOf(ans.sender))} answered`} ${when(ans.at)}` : answered ? "Answered" : toOwner ? "Asks you" : `Asked ${esc(addressee)}`;
  const opts = q.options.map(o => optionHtml(o, p, ctx, a)).join("");
  // With no option flagged, a recommendation is one block after the options; it is never dropped (D-390-1).
  const recw = !q.options.some(o => o.recommended) && String(q.recommendation || "").trim() ? mdHtml(q.recommendation, ctx.ids, "recw") : "";
  // The answer buttons sit in the card, after its last line, and only on the question the owner owes; an answered card shows the answer there.
  const open = ctx.thread && ctx.thread.posts ? openQuestion(ctx.thread) : null, picked = a && a.opt;
  const latest = !!open && open.id === p.id;
  const owed = toOwner && !answered && p.sender !== OWNER && !!ctx.thread && ctx.thread.state === "open" && Array.isArray(ctx.thread.owes) && ctx.thread.owes.includes(OWNER);
  // A card is the only way to answer its question by button: its options are text, and the owner replies in words (D-255-1).
  const answer = latest && !p.card ? `<div class="picks" role="group" aria-label="Your answer">${q.options.map(o =>
      `<button type="button" class="pick" data-pick="${esc(o.key)}" data-q="${esc(p.id)}" aria-pressed="${!!state.pick && state.pick.post === p.id && state.pick.key === o.key}">${esc(o.key)}, ${esc(o.label)}</button>`).join("")}</div>`
    : picked ? `<p class="answered"><b>${ans.sender === OWNER ? "Your answer" : `${esc(nameOf(ans.sender))}'s answer`}:</b> ${esc(picked.key)}, ${esc(picked.label)}</p>${note}` : "";
  return `<section class="question${owed ? " owed" : ""}${answered ? " done" : ""}${hit}" aria-label="${aria}"${a && a.opt ? ` data-answer="${esc(a.ans.id)}"` : ""}>
    <div class="qlabel">${label}${answered ? toggle(true) : ""}</div><p class="head">${headHtml(headOf(p))}</p>
    ${q.context.length ? `<ul class="ctx">${q.context.map(c => `<li>${mdHtml(c, ctx.ids)}</li>`).join("")}</ul>` : ""}${opts}${recw}${p.card && p.card_text ? mdHtml(p.card_text, ctx.ids, "cardtext") : ""}${toOwner ? mergePast(t.ci_failed) : ""}${wholeChange(q.diffs || [], `q${p.id}`)}${answer}</section>`;
}
/* A permission request's card (console-api.md, Amendment 2026-12-05 (8)): what the role wants to run, its reason, the tool
   and its input cut at 2,000 bytes with Show all, how long it has waited, and while it waits Allow once and Deny. The reason
   and the input are text a model wrote: each is escaped and drawn as plain text, never through the Markdown renderer, so
   nothing in them shows as bold, a link or a control. Answered or expired, it keeps all but the buttons and says how it
   was ruled; "Not answered" is not drawn as a deny. Edged in yellow only while it waits. */
const waitWords = ms => { const m = Math.floor(Math.max(0, ms) / 60000); return m < 1 ? "under a minute" : m < 60 ? `${m} min` : `${Math.floor(m / 60)} h${m % 60 ? ` ${m % 60} min` : ""}`; };
const waitingFor = r => `Waiting ${waitWords(Date.now() - r.asked_at)}`;
/* A poll that finds nothing new draws nothing, so a waiting card's wait would stop moving: the poll draws again when the wait it
   shows is no longer the wait it would show now. */
const shownWait = {};
function waitStale() {
  const o = state.open, v = o && o.kind === "topic" ? data[openSources()[0]] : null;
  return !!v && Array.isArray(v.posts) && v.posts.some(p => p.permission && p.permission.state === "waiting" && shownWait[p.permission.id] !== waitingFor(p.permission));
}
function permissionHtml(p) {
  const r = p.permission, who = esc(nameOf(p.sender)), waiting = r.state === "waiting";
  const whole = r.input_more ? data[`permissions/${r.id}`] : null;
  const more = r.input_more && !whole ? `<button type="button" class="qshow" data-perm-all="${esc(r.id)}">Show all</button>` : "";
  const hidden = r.hidden > 0 ? `<p class="pline">${r.hidden === 1 ? "1 value" : `${r.hidden} values`} hidden: Allow runs the full command</p>` : "";
  // asked_before counts the earlier requests; the line counts this one too.
  const before = r.asked_before > 0 ? `<p class="pline">Asked ${r.asked_before + 1} times this week. A standing rule is yours to add in the harness's settings</p>` : "";
  const ruled = { allowed: "Allowed", denied: "Denied", expired: "Not answered" }[r.state] || "Answered";
  const status = waiting ? waitingFor(r) : `${ruled} ${when(r.answered_at)}`;
  if (waiting) shownWait[r.id] = status;
  const note = r.state === "denied" && r.note ? `<p class="pnote">${esc(r.note)}</p>` : "";
  const acts = waiting ? `<div class="picks" role="group" aria-label="Your answer"><button type="button" class="pick" data-perm-allow="${esc(r.id)}">Allow once</button><button type="button" class="pick" data-perm-deny="${esc(r.id)}">Deny</button></div>` : "";
  return `<section class="perm${waiting ? " owed" : ` done ${esc(r.state)}`}" aria-label="${who} wants to run a command${waiting ? "" : `, ${esc(status)}`}">
    <p class="head">${who} wants to run a command</p>
    <p class="psays">${who} says</p><p class="preason">${esc(r.reason)}</p>
    <p class="ptool">${esc(r.tool)}</p><pre class="pinput"><code>${esc(whole ? whole.input : r.input)}</code></pre>${more}${hidden}
    <p class="pstate">${esc(status)}</p>${note}${before}${acts}</section>`;
}
/* Deny opens a one-line note, which may be empty, and sends the answer with it. */
function denySheet(id) {
  openSheet(`<h3 id="sheet-title">Deny this command?</h3><p class="q">The role is told it was denied, with your note if you write one.</p>
    <div class="field"><label for="deny-note">Note <span class="note">Optional.</span></label><textarea id="deny-note" rows="1"></textarea></div>`,
  () => { const t = $("#deny-note"), note = t ? String(t.value).trim() : ""; return send(`permissions/${encodeURIComponent(id)}`, note ? { answer: "deny", note } : { answer: "deny" }, "Denied"); }, "Deny", true);
}
/* Under a question to the owner while its ticket is stopped on a failing check (its last record a `ci_failed` park): the
   console's own line, since yard never merges past red CI and the owner answers in the thread (console-api.md, the cards
   table). yardd says only that the park is the last record, and the pull request. */
function mergePast(red) {
  if (!red) return "";
  const url = httpsOnly(red.pr_url), pr = url ? `: <a href="${esc(url)}" target="_blank" rel="noopener noreferrer" data-ext="PR #${esc(red.pr)}">pull request #${esc(red.pr)}</a>` : "";
  return `<p class="mergepast">Yard will not merge it. Merging past it is yours alone, on GitHub${pr}.</p>`;
}
/* A question's diffs under "The whole change": each file's first `shown` lines, the rest opening in place. */
function wholeChange(diffs, key = "") {
  if (!diffs.length) return "";
  const code = lines => `<pre><code>${esc(lines.join("\n"))}</code></pre>`;
  return `<div class="whole md"><p><b>The whole change</b></p>${diffs.map((d, i) => {
    const lines = d.text.replace(/\n$/, "").split("\n"), rest = lines.slice(d.shown);
    return `<p><code>${esc(d.path)}</code></p>${code(lines.slice(0, d.shown))}${rest.length ? foldHtml(`${key}.d${i}`, `${rest.length} more lines`, code(rest)) : ""}`;
  }).join("")}</div>`;
}
/* Text cut short: a long post, a code excerpt. Closed, "Show more" (or "<n> more lines") sits after the first part; open,
   that control is gone and "Show less" sits at the foot of the rest, so a reader who has read to the end folds it there
   (D-362-1). Each is a button whose aria-expanded tells the state. A yardd card's detail keeps its own <details>. */
const foldId = key => `fold-${String(key).replace(/[^A-Za-z0-9_-]/g, "_")}`;
function foldHtml(key, more, rest, whole = false) {
  const open = state.unfolded.has(key), k = esc(key), id = esc(foldId(key));
  return `<div class="fold"${whole ? " data-whole" : ""}><button type="button" class="foldbtn" data-fold="${k}" data-fold-to="open" aria-expanded="false" aria-controls="${id}"${open ? " hidden" : ""}>${esc(more)}</button>`
    + `<div class="foldrest" id="${id}"${open ? "" : " hidden"}>${rest}<button type="button" class="foldbtn" data-fold="${k}" data-fold-to="close" aria-expanded="true" aria-controls="${id}">Show less</button></div></div>`;
}
/* The part of the thread's scrolling box that the sticky header and the composer do not cover, in viewport px. */
function clearArea(el) {
  const box = scrollBox(el), page = box === document.scrollingElement;
  let top = page ? 0 : box.getBoundingClientRect().top, bottom = page ? window.innerHeight : box.getBoundingClientRect().bottom;
  const head = document.querySelector("#thread > header"), foot = document.querySelector("#thread .composer, #thread > .archbar");
  if (head && head.getClientRects().length) top = Math.max(top, head.getBoundingClientRect().bottom);
  if (foot && foot.getClientRects().length) bottom = Math.min(bottom, foot.getBoundingClientRect().top);
  return { box, top, bottom };
}
/* Opens or closes a fold in place. On close, its opening control is brought fully into the clear area by the least scroll,
   at once (no smooth scroll), and takes focus; when it is already fully in view nothing scrolls. */
function toggleFold(b) {
  const fold = b.closest(".fold"), key = b.dataset.fold, open = b.dataset.foldTo === "open";
  if (!fold) return;
  const more = fold.querySelector(':scope > [data-fold-to="open"]'), rest = fold.querySelector(":scope > .foldrest");
  if (open) state.unfolded.add(key); else state.unfolded.delete(key);
  more.hidden = open; rest.hidden = !open;
  // A long post's rest is its whole body: open, it takes the place of the folded part before the fold.
  const head = fold.dataset && fold.dataset.whole !== undefined ? fold.previousElementSibling : null;
  if (head) head.hidden = open;
  if (open) { const less = rest.querySelector(':scope > [data-fold-to="close"]'); if (less) less.focus({ preventScroll: true }); return; }
  if (canMeasure()) {
    const { box, top, bottom } = clearArea(more), by = scrollToShow(more.getBoundingClientRect(), top, bottom);
    if (by) box.scrollTop += by;
  }
  more.focus({ preventScroll: true });
}
/* How far to scroll (px, + is down) to bring the box r fully between top and bottom, by the least amount; 0 when it is
   already there. A box taller than the area is brought to its top. */
const scrollToShow = (r, top, bottom) => r.top < top ? r.top - top : r.bottom > bottom ? Math.min(r.bottom - bottom, r.top - top) : 0;
/* A thread's root carries no Reply, in the button, the menu or the sheet: replying to the thread is the box itself. In a
   Direct conversation the first post is a message like any other, and every message keeps Reply (D-363-1). */
const rootId = t => t && t.id != null && !(Array.isArray(t.members) && isDirect(t)) ? t.id : null;
const isRoot = (p, t) => p.id === rootId(t);
/* A post's actions (Amendment 2026-12-07 (20), "A post's actions"). From 900px a bar shows at the post's top right while it
   is hovered or has focus: Reply, Copy text, Copy link and ⋯, which opens the post's menu. Under 900px the bar is hidden;
   a long press opens the same rows as a sheet. A post of a done thread takes a reply, which reopens it; a Direct post of a
   done thread takes none. */
const canReply = (p, t) => !!t && p.state !== "closed" && !isRoot(p, t);
const ICON = {
  reply: `<svg viewBox="0 0 20 20" aria-hidden="true"><path d="M8 5 3 10l5 5M3.5 10H12a5 5 0 0 1 5 5v1"/></svg>`,
  copy: `<svg viewBox="0 0 20 20" aria-hidden="true"><rect x="7" y="7" width="10" height="10" rx="2"/><path d="M13 4.5V4a1 1 0 0 0-1-1H4a1 1 0 0 0-1 1v8a1 1 0 0 0 1 1h.5"/></svg>`,
  link: `<svg viewBox="0 0 20 20" aria-hidden="true"><path d="M8.5 11.5a3.5 3.5 0 0 0 5 0l2.5-2.5a3.5 3.5 0 0 0-5-5L9.8 5.2M11.5 8.5a3.5 3.5 0 0 0-5 0L4 11a3.5 3.5 0 0 0 5 5l1.2-1.2"/></svg>`,
  quote: `<svg viewBox="0 0 20 20" aria-hidden="true"><path d="M4 4v12M8 7h8M8 10.5h8M8 14h5"/></svg>`,
  dots: `<svg viewBox="0 0 20 20" aria-hidden="true"><circle cx="4.5" cy="10" r="1.5"/><circle cx="10" cy="10" r="1.5"/><circle cx="15.5" cy="10" r="1.5"/></svg>`
};
const barButton = (icon, label, attrs) => `<button type="button" class="pb" ${attrs} aria-label="${label}" title="${label}">${ICON[icon]}</button>`;
function postBar(p, ctx) {
  const id = esc(p.id), open = !!state.menu && String(state.menu.pid) === String(p.id);
  return `<div class="pbar" role="toolbar" aria-label="Actions on this post">${canReply(p, ctx && ctx.thread) ? barButton("reply", "Reply", `data-replyto="${id}"`) : ""}${barButton("copy", "Copy text", `data-copy="${id}"`)}${barButton("link", "Copy link", `data-copylink="${id}"`)}${barButton("dots", "More actions", `data-pmenu="${id}" aria-haspopup="menu" aria-expanded="${open}"`)}</div>`;
}
function quoteLine(p) { return p ? `${nameOf(p.sender)}: ${headOf(p)}` : "the post it answers"; }
/* A quote line only when the writer chose to quote: the owner with the Reply control, a role with `yard post --quote`.
   It is drawn from the post's `quote` alone, which yardd fills in; reply_to by itself draws nothing (console-cards.md, A
   quoted post). Nor is it drawn when the quoted post is the thread's root or the post drawn directly above, event lines
   skipped: the reader already sees it. A Direct conversation has no root (D-363-1). A reply whose body begins with a "> "
   block quotes a passage, which is the quote the reader sees, so it draws none either (D-289-1). */
function quotes(p, ctx) {
  const q = p.quote;
  if (!q || q.id == null || p.kind === "answer") return null;
  if (/^> /.test(String(p.text || ""))) return null;
  if (q.id === rootId(ctx.thread)) return null;
  const i = ctx.posts.indexOf(p);
  let above = null;
  for (let j = i - 1; j >= 0; j--) if (!isLine(ctx.posts[j])) { above = ctx.posts[j]; break; }
  if (above && above.id === q.id) return null;
  return q;
}
/* The quote line: the quoted post's sender and line; a press goes to that post (goToQuote). */
const quoteHtml = q => q ? `<button type="button" class="quote" data-goquote="${esc(q.id)}" aria-label="Go to ${esc(nameOf(q.sender))}'s post: ${esc(q.line)}">${esc(nameOf(q.sender))}: ${esc(q.line)}</button>` : "";
/* The owner's post carries one tick, beside its time: grey once stored, filled blue once every role that owes the next post has picked it up. */
function tickHtml(p) {
  if (!Array.isArray(p.picked_up)) return "";
  const all = !!p.picked_up_by_all, lines = p.picked_up.map(x => `Picked up by ${x.role}, ${hm(x.at)}`);
  const label = (all ? lines : ["Sent", ...lines]).join("\n");
  return `<span class="tick${all ? " read" : ""}" role="img" aria-label="${esc(label.replace(/\n/g, ". "))}" title="${esc(label)}"><svg viewBox="0 0 16 16" width="16" height="16" aria-hidden="true"><circle cx="8" cy="8" r="6.5"/><path d="M5 8.2l2 2 4-4.4"/></svg></span>`;
}
/* A role's post to the owner is drawn whole; past 2,000 bytes it shows the first 2,000, cut at a line end, never inside a
   character, and "Show more". "Show more" opens the whole body, rendered once as one Markdown document, never the rest as
   a second piece: text after the cut stays in its list item, quote or fence (D-373-1). The folded part closes a fence the
   cut falls in, so it renders as code; an open list or quote in it simply ends at the cut. */
const TEXT_CUT = 2000, utf8 = s => new TextEncoder().encode(s).length;
/* The fence still open at the end of the text, or null: { prefix, mark, line }. CommonMark: a fence of three or more
   backticks or tildes, indented at most three spaces, inside any depth of blockquote (the prefix of ">" markers); it
   closes on a line at the same depth of the same character, at least as long, and nothing else. */
const quoteDepth = prefix => (prefix.match(/>/g) || []).length;
function openFence(text) {
  let open = null;
  for (const line of text.split("\n")) {
    const m = /^((?: {0,3}> ?)*) {0,3}(\x60{3,}|~{3,})(.*)$/.exec(line);
    if (!m) continue;
    const [, prefix, mark, after] = m;
    if (!open) { if (!(mark[0] === "\x60" && after.includes("\x60"))) open = { prefix, mark, line: line.replace(/^ {0,3}/, "") }; }
    else if (quoteDepth(prefix) === quoteDepth(open.prefix) && mark[0] === open.mark[0] && mark.length >= open.mark.length && !after.trim()) open = null;
  }
  return open;
}
function longText(text, ids, key = "") {
  text = String(text || "");
  if (utf8(text) <= TEXT_CUT) return mdHtml(text, ids, "text");
  // n: the length, in UTF-16 units, of the longest run of whole characters within TEXT_CUT bytes; never inside a pair.
  let n = 0, bytes = 0;
  for (const ch of text) { const b = utf8(ch); if (bytes + b > TEXT_CUT) break; bytes += b; n += ch.length; }
  const nl = text.lastIndexOf("\n", n - 1), cut = nl > 0 && text[n] !== "\n" ? nl : n;
  let head = text.slice(0, cut).replace(/\s+$/, "");
  const fence = openFence(head);
  if (fence) head += "\n" + fence.prefix + fence.mark;
  // Open, the whole body (one Markdown document, D-373-1) takes the place of the folded part, so the folded part is hidden.
  const shown = mdHtml(head, ids, "text");
  return `${state.unfolded.has(key) ? shown.replace('<div class="text md"', '<div class="text md" hidden') : shown}${foldHtml(key, "Show more", mdHtml(text, ids, "text"), true)}`;
}
/* Event lines: small, grey and centred. They are not posts, so they also end a run of one writer's posts. */
const isLine = p => p.kind === "event" || p.kind === "closed";
const GROUP_MS = 5 * 60 * 1000;
/* Whether p continues the run of the post before it: one writer, within five minutes, nothing between. */
const inRun = (p, prev) => !!prev && !isLine(prev) && !isLine(p) && prev.sender === p.sender && p.at - prev.at >= 0 && p.at - prev.at <= GROUP_MS;
/* Every post, the owner's and a role's alike: the writer's mark, the name ("You" for the owner), the time, the tick on the
   owner's own, then the text at full width, and a question's card under it, as wide as the
   thread's column from 900px. A post that continues its writer's run
   shows its time but not the mark and name again. A role's post is drawn whole, with "Show more" past 2,000 bytes, the
   owner a member of the thread or not; only a card from yardd keeps its detail behind "Show the detail" (Amendment
   2026-12-07 (16)). A post takes focus, so a keyboard reaches its menu at every width. */
function postHtml(p, ctx, prev) {
  if (p.kind === "event") return `<p class="event" id="post-${esc(p.id)}">${esc(p.text || headOf(p))}</p>`;
  if (p.kind === "closed") return `<p class="event" id="post-${esc(p.id)}">${p.sender === OWNER ? "You marked this thread done" : `${esc(nameOf(p.sender))} marked this thread done`} at ${when(p.at)}.${p.text ? ` “${esc(p.text)}”` : ""}${p.sender === OWNER ? tickHtml(p) : ""}</p>`;
  const q = quotes(p, ctx), cont = inRun(p, prev), own = p.sender === OWNER;
  const quote = quoteHtml(q);
  const tagged = [p.tags.length ? `tagged ${andList(p.tags.map(esc))}` : "", p.cc.length ? `copied ${andList(p.cc.map(esc))}` : ""].filter(Boolean).join(", ");
  const name = `${esc(nameOf(p.sender))}${p.kind === "answer" ? " answered" : ""}`;
  const who = `<div class="who">${cont ? SR(name) : `<b>${name}</b>`} <time>${when(p.at)}</time>${own ? tickHtml(p) : ""}${tagged ? `<span class="tags">, ${tagged}</span>` : ""}</div>`;
  let text;
  if (p.question || p.permission) text = "";   // a question's text is its title, which heads its card; a permission's text is its card
  else if (p.card_rule) {
    // A card from yardd: its text is read open, below the headline its first line repeats; its detail, when it has one, is kept apart, closed, as written.
    const t = String(p.text || ""), rest = firstLine(t) === headOf(p) ? t.slice(firstLine(t).length).trim() : t;
    text = `<p class="head">${headHtml(headOf(p))}</p>${rest ? `<div class="body">${mdHtml(rest, ctx.ids)}</div>` : ""}${p.detail ? `<details><summary><span class="more">Show the detail</span><span class="less">Hide the detail</span></summary><pre class="detail">${esc(p.detail)}</pre></details>` : ""}`;
  }
  else if (own) text = mdHtml(p.text, ctx.ids, "text");
  else text = longText(p.text, ctx.ids, `p${p.id}`);
  const card = p.question ? questionHtml(p, ctx.thread || { id: null }, ctx) : p.permission ? permissionHtml(p) : "";
  const acts = `${canReply(p, ctx.thread) ? "Reply, " : ""}Copy text and Copy link`;
  const marked = state.marked && state.marked.id === p.id && Date.now() < state.marked.until;
  const menuOn = state.menu && String(state.menu.pid) === String(p.id);
  return `<article class="post${cont ? " cont" : ""}${marked ? " marked" : ""}${menuOn ? " menu-on" : ""}" id="post-${esc(p.id)}" data-sender="${esc(p.sender)}" data-pid="${esc(p.id)}" tabindex="0" aria-label="${esc(nameOf(p.sender))}, ${esc(when(p.at))}. Menu key for ${acts}">${cont ? `<span class="gap" aria-hidden="true"></span>` : mark(p.sender)}<div>
    ${who}${quote}${text}${filesHtml(p)}${card ? `</div>${card}<div class="after">` : ""}${askButton(p)}</div>${postBar(p, ctx)}</article>`;
}
/* A post's files (Amendment 2026-12-06 (12)): images in a row that wraps, under the text, each in a box sized from its
   width and height before it loads, loaded as it nears the screen, opened at full size by a press; any other file a row
   that opens the viewer in a new tab. */
const fileUrl = id => FIXTURES ? `fixtures/files/${encodeURIComponent(id)}` : `api/files/${encodeURIComponent(id)}`;
const KIND_SIGN = { pdf: "PDF", html: "HTML", svg: "SVG", markdown: "MD", csv: "CSV", json: "JSON", text: "TXT" };
function filesHtml(p) {
  const fs = Array.isArray(p.files) ? p.files : [];
  if (!fs.length) return "";
  const gone = f => f.removed ? `<p class="file gone">${esc(f.name)} was removed</p>` : `<p class="file gone">${esc(f.name)} is missing</p>`;
  const imgs = fs.filter(f => !f.removed && !f.missing && f.width > 0 && f.height > 0).map(f =>
    `<a class="img" href="${esc(fileUrl(f.id))}" target="_blank" rel="noopener" style="--w:${Number(f.width)};--h:${Number(f.height)}" aria-label="${esc(f.name)}, open at full size"><img src="${esc(fileUrl(f.id))}" width="${Number(f.width)}" height="${Number(f.height)}" alt="${esc(f.name)}" loading="lazy" decoding="async"></a>`);
  const rows = fs.map(f => f.removed || f.missing ? gone(f) : f.width > 0 && f.height > 0 ? ""
    : `<a class="file" href="files/${esc(f.id)}" target="_blank" rel="noopener"><span class="kind" aria-hidden="true">${esc(KIND_SIGN[f.kind] || "FILE")}</span><span class="fname">${esc(f.name)}</span><span class="fsize">${esc(sizeText(f.size))}</span></a>`);
  return `<div class="files">${imgs.length ? `<div class="imgs">${imgs.join("")}</div>` : ""}${rows.join("")}</div>`;
}
/* A card from yardd draws the controls its text names: "Ask <role>", a button that starts a thread to that role with the card's first line quoted. */
function askButton(p) {
  if (p.sender !== "yardd") return "";
  const text = String(p.text || ""), m = /^Ask ([a-z0-9_-]+): /m.exec(text);
  return m ? ` <button type="button" class="new" data-ask="${esc(m[1])}" data-asked="${esc(headOf(p))}">Ask ${esc(m[1])}</button>` : "";
}
/* A line for each day: before the first post, and between two posts on different calendar days of the device. */
const dayKey = ms => { const d = new Date(ms); return `${d.getFullYear()}-${d.getMonth()}-${d.getDate()}`; };
function dayLabel(ms, now = Date.now()) {
  const d = new Date(ms), n = new Date(now);
  const days = Math.round((new Date(n.getFullYear(), n.getMonth(), n.getDate()) - new Date(d.getFullYear(), d.getMonth(), d.getDate())) / 864e5);
  if (days <= 0) return "Today";
  if (days === 1) return "Yesterday";
  return `${WEEKDAY[d.getDay()]} ${d.getDate()} ${MONTH[d.getMonth()]}${d.getFullYear() === n.getFullYear() ? "" : ` ${d.getFullYear()}`}`;
}
function postsHtml(ctx) {
  let h = "", prev = null;
  const hidden = foldedAnswers(ctx);
  for (const p of ctx.posts) {
    if (hidden.has(p.id)) continue;
    if (!prev || dayKey(p.at) !== dayKey(prev.at)) h += `<p class="day" role="separator">${esc(dayLabel(p.at))}</p>`;
    h += postHtml(p, ctx, prev);
    prev = p;
  }
  return h;
}
/* The question in a thread the owner still owes an answer to, if any. */
function openQuestion(t) {
  if (t.state !== "open") return null;
  const qs = t.posts.filter(p => p.question && p.answered == null && p.to === OWNER && p.sender !== OWNER);
  return qs.length && t.owes.includes(OWNER) ? qs[qs.length - 1] : null;
}
function threadCtx(t) {
  return { thread: t, posts: t.posts, ids: new Set(t.posts.map(p => p.id)) };
}
function summaryHtml(t) {
  const s = t.summary;
  if (!s || !state.shown.has(t.id)) return "";
  if (s.pending && !s.text) return `<div class="summary on"><p>Summarising… This takes about a minute. You can keep reading.</p></div>`;
  const failed = s.error ? `<p class="by">The last summary failed: ${esc(s.error)}.</p>` : "";
  if (!s.text) return failed ? `<div class="summary on">${failed}</div>` : "";
  const n = t.posts.filter(p => p.id <= s.upto).length;
  return `<div class="summary on"><p><b>Where this stands.</b> ${esc(s.text)}</p><p class="by">Written for you from ${n} posts, up to ${hm(s.at)}.${s.pending ? " A newer one is being written." : s.upto !== t.last_id ? " There are newer posts it does not cover; hide the summary and show it again for a new one." : ""}</p>${failed}</div>`;
}
/* The place a thread's bar names (Amendment 2026-12-07 (19), D-382-1): its piece of work; a Direct thread, the owner
   and one role, names that role and links to their Direct conversation; any other thread with no work is General's. */
function placeLink(t) {
  const role = !t.work && isDirect(t) ? t.members.find(m => m !== OWNER) : null;
  const [href, name] = t.work ? [`#w/${t.work}`, placeOf(t)] : role ? [`#dm/${role}`, nameOf(role)] : ["#general", "General"];
  return `<a class="place" href="${esc(href)}" data-place>${esc(name)}</a>`;
}
/* The members, the owner first, then in the thread's own order. */
const membersOf = t => t.members.slice().sort((a, b) => (b === OWNER) - (a === OWNER));
/* The members as overlapping marks and their count. Hovering or focusing names every member; pressing lists them. */
function peopleButton(t) {
  const ms = membersOf(t), names = andList(ms.map(nameOf));
  return `<button type="button" class="people" data-people="${esc(t.id)}" aria-haspopup="dialog" aria-label="${ms.length} ${ms.length === 1 ? "member" : "members"}: ${esc(names)}">
    <span class="marks" aria-hidden="true">${ms.map(m => mark(m, true)).join("")}</span><span class="n" aria-hidden="true">${ms.length}</span><span class="tip" role="tooltip" aria-hidden="true">${esc(names)}</span></button>`;
}
/* The thread's bar is one quiet row (Amendment 2026-12-07 (19)): from 900px the place, the title, the members, ⋯, Expand
   and Close; under it Back, the title and ⋯, with the place and the members first in ⋯'s sheet. The title is cut to one
   line; pressing it shows the whole title, wrapped, in a panel under the bar. Expand shows the thread by itself and then
   reads "Collapse thread", which puts the channel back (Amendment 2026-12-09 (23), "The thread card"). */
const TX = {
  expand: '<svg viewBox="0 0 20 20" width="20" height="20" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 3.5h4.5V8M8 16.5H3.5V12M16.5 3.5 11 9M3.5 16.5 9 11"/></svg>',
  collapse: '<svg viewBox="0 0 20 20" width="20" height="20" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M16 9h-4.5V4.5M4 11h4.5v4.5M11.5 9 17 3.5M8.5 11 3 16.5"/></svg>',
  close: '<svg viewBox="0 0 20 20" width="20" height="20" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true"><path d="M5 5l10 10M15 5 5 15"/></svg>'
};
function soloButton() {
  const label = state.solo ? "Collapse thread" : "Expand thread";
  return `<button type="button" class="ico tx" data-solo aria-label="${label}" title="${label}">${state.solo ? TX.collapse : TX.expand}</button>`;
}
const closeButton = () => `<button type="button" class="ico tx" data-closethread aria-label="Close thread" title="Close thread">${TX.close}</button>`;
function threadHead(t, back) {
  const full = state.full === String(t.id);
  return `<header class="one"><div><h2>${back}${placeLink(t)}<span class="sep" aria-hidden="true"> / </span><button type="button" class="ttl" id="thread-title" data-fulltitle aria-expanded="${full}" aria-controls="thread-full" title="${esc(t.title)}">${esc(t.title)}</button></h2></div>
    ${peopleButton(t)}<button type="button" class="ico dots" data-more="${esc(t.id)}" aria-haspopup="dialog" aria-label="Thread actions" title="Thread actions"><span aria-hidden="true">⋯</span></button>${soloButton()}${closeButton()}
    <p class="fullpanel" id="thread-full"${full ? "" : " hidden"}>${esc(t.title)}</p></header>`;
}
/* Who the next post would start, and who is reading now. */
function startsLine(reading, tags, cc) {
  const live = reading.map(r => r.role), p = [];
  const start = tags.filter(n => !live.includes(n)), on = tags.filter(n => live.includes(n));
  if (start.length) p.push(`Sending starts a session for ${andList(start.map(nameOf))}.`);
  if (on.length) p.push(`${andList(on.map(nameOf))} ${on.length > 1 ? "are" : "is"} already reading, so nothing new starts.`);
  if (cc.length) p.push(`${andList(cc.map(nameOf))} ${cc.length > 1 ? "are copied in and start" : "is copied in and starts"} nothing.`);
  return p.join(" ");
}

/* ---------- the box: @ and # name where a message goes (Amendment 2026-12-07 (17)) ----------
   A pick is { kind: "tag" | "cc" | "work" | "general", name, at }: what was picked and where its name stands in the text.
   A tag, a copy or a channel comes from a pick and from nothing else: the box remembers each pick and moves it with edits
   made elsewhere, and on Send a pick counts while its name is still whole in the text. The text is never read for names,
   so a name typed after Escape, or pasted, is plain text. */
const pickText = p => p.kind === "tag" ? `@${p.name}` : p.kind === "cc" ? `cc @${p.name}` : p.kind === "general" ? "#general" : `#${p.name}`;
const isChan = p => p.kind === "work" || p.kind === "general";
const whole = (text, p) => text.startsWith(pickText(p), p.at) && !/[\w-]/.test(text.charAt(p.at + pickText(p).length));
function picksOf(k) {
  let ps;
  try { ps = JSON.parse(store.get(PICKS(k)) || "[]"); } catch { ps = []; }
  return Array.isArray(ps) ? ps.filter(p => p && typeof p.name === "string" && Number.isInteger(p.at) && ["tag", "cc", "work", "general"].includes(p.kind)) : [];
}
const boxOf = k => ({ text: draft.get(k), picks: picksOf(k) });
function saveBox(k, b) {
  draft.set(k, b.text);
  if (b.text) store.set(PICKS(k), b.picks.length ? JSON.stringify(b.picks) : "");
}
/* The one edit that turns `from` into `to`: [at, at + del) replaced by `ins` characters. The caret, where known, places
   it when the text alone cannot say (a letter typed beside the same letter). */
function editOf(from, to, caret) {
  // Where the caret says it: the text after the caret is what the edit left, and the common start comes only before it.
  if (caret != null && caret <= to.length && to.length - caret <= from.length && from.endsWith(to.slice(caret))) {
    const b = to.length - caret, max = Math.min(caret, from.length - b);
    let a = 0;
    while (a < max && from[a] === to[a]) a++;
    return { at: a, del: from.length - a - b, ins: to.length - a - b };
  }
  let a = 0;
  while (a < Math.min(from.length, to.length) && from[a] === to[a]) a++;
  let b = 0;
  while (b < Math.min(from.length, to.length) - a && from[from.length - 1 - b] === to[to.length - 1 - b]) b++;
  return { at: a, del: from.length - a - b, ins: to.length - a - b };
}
/* A position after an edit, or null when the edit took it away. */
const shiftPos = (pos, len, e) => pos + len <= e.at ? pos : pos >= e.at + e.del ? pos + e.ins - e.del : null;
const shiftPicks = (picks, e) => picks.flatMap(p => { const at = shiftPos(p.at, pickText(p).length, e); return at == null ? [] : [{ ...p, at }]; });
/* Replaces [from, to) of a box's text with `str`, moving its picks. */
function spliceBox(b, from, to, str) {
  const e = { at: from, del: to - from, ins: str.length };
  return { text: b.text.slice(0, from) + str + b.text.slice(to), picks: shiftPicks(b.picks, e) };
}
/* What the picks still whole in the text name: tagged roles, copied roles and the one channel. */
function namesOf(b) {
  const ps = b.picks.filter(p => whole(b.text, p)).sort((x, y) => x.at - y.at);
  const uniq = a => [...new Set(a)];
  const cc = uniq(ps.filter(p => p.kind === "cc").map(p => p.name));
  return { tags: uniq(ps.filter(p => p.kind === "tag").map(p => p.name)).filter(n => !cc.includes(n)), cc, chan: ps.filter(isChan).pop() || null };
}
/* A Direct box, the Direct composer or a Direct thread's reply box, names its own role and no other (Amendment 2026-12-09
   (24)): the role, or null for any other box. */
const directRole = c => c.direct || (c.thread && Array.isArray(c.thread.members) && isDirect(c.thread) ? c.thread.members.find(m => m !== OWNER) : null);
const mayName = (c, name) => !directRole(c) || name === directRole(c);
/* The box's picks as a send reads them: in a Direct box a pick of another role, restored with a draft, is dropped and its
   name stays as plain text. */
const boxFor = (c, b) => ({ text: b.text, picks: b.picks.filter(p => isChan(p) || mayName(c, p.name)) });
/* A Direct box drops the stored picks of other roles when it is drawn: the thread may move to General later, and a pick
   that was only hidden would then come back and send. */
function dropOthers(c) {
  if (!directRole(c)) return;
  const ps = picksOf(c.id), keep = ps.filter(p => isChan(p) || mayName(c, p.name));
  if (keep.length !== ps.length) store.set(PICKS(c.id), keep.length ? JSON.stringify(keep) : "");
}
/* Where a new thread goes, by its picks ("Where a new thread goes"). */
function newThreadTo(b) {
  const { tags, cc, chan } = namesOf(b);
  if (chan && chan.kind === "work") return { work: chan.name, to: null, tags, cc };
  if (!tags.length) return { work: null, to: null, tags: [], cc };
  if (chan && chan.kind === "general" && tags.length === 1) return { work: null, to: null, tags, cc };   // D-408-1: stays in General
  return { work: null, to: tags.length > 1 ? tags : tags[0], tags: [], cc };
}
/* Where a new thread starts: in a channel with its #<slug> picked, on a role's page with @<role> picked, else empty. A
   thread that continues another takes that one's channel only where the page has no start of its own. */
function startOf() {
  const v = state.view, c = state.continues;
  const p = v.startsWith("w/") ? { kind: "work", name: v.slice(2) } : v === "general" ? { kind: "general", name: "general" }
    : v.startsWith("dm/") ? { kind: "tag", name: v.slice(3) } : c && c.work ? { kind: "work", name: c.work } : null;
  return p ? { text: pickText(p) + " ", picks: [{ ...p, at: 0 }] } : { text: "", picks: [] };
}
/* A draft that holds nothing but picked names says nothing of its own. */
const onlyNames = b => !b.picks.filter(p => whole(b.text, p)).sort((x, y) => y.at - x.at)
  .reduce((t, p) => t.slice(0, p.at) + t.slice(p.at + pickText(p).length), b.text).trim();
/* Takes the picks `which` names out of a box, with their text and the space after it. */
function dropPicks(b, which) {
  for (const x of b.picks.filter(which).sort((u, v) => v.at - u.at)) {
    const end = x.at + pickText(x).length, ok = whole(b.text, x);
    b = { text: b.text, picks: b.picks.filter(y => y !== x) };
    if (ok) b = spliceBox(b, x.at, end + (b.text[end] === " " ? 1 : 0), "");
  }
  return b;
}
/* Opening a new thread: any draft is kept with its picks, one of names only too (after leaving the thread or a reload),
   wherever it was started; an empty one takes where this thread starts. A card's Ask <role> puts its quote in front and
   makes the thread to that role: the role is tagged (not copied), any other tag and any channel goes. */
function startNew() {
  let b = boxOf("new");
  const here = startOf();
  if (state.ask) {
    const { role, quote } = state.ask, head = `${quote}@${role} `;
    state.ask = null;
    if (onlyNames(b)) b = { text: head, picks: [{ kind: "tag", name: role, at: quote.length }] };
    else {
      b = dropPicks(b, x => isChan(x) || x.kind === "tag" || (x.kind === "cc" && x.name === role));
      b = b.text.startsWith(quote) ? spliceBox(b, quote.length, quote.length, `@${role} `) : spliceBox(b, 0, 0, head);
      b.picks.push({ kind: "tag", name: role, at: quote.length });
    }
  } else if (!b.text.trim()) b = here;
  saveBox("new", b);
}
/* The panel's rows: roles, or channels (channels and standing channels that are current, then General; once letters are
   typed, hidden channels too, after the rest). */
function panelRows(c) {
  const p = state.panel, ta = $("#reply-text");
  return p ? rowsFor(c, p.kind, ta ? ta.value.slice(p.at + 1, caretOf(ta)) : "") : [];
}
function rowsFor(c, kind, typed) {
  const q = typed.toLowerCase();
  const m = (slug, name) => !q || slug.toLowerCase().includes(q) || name.toLowerCase().includes(q);
  if (kind === "role") return roles().filter(r => mayName(c, r) && m(r, nameOf(r))).map(r => ({ kind: "tag", name: r, label: nameOf(r) }));
  if (!c.isNew) return [];
  const ws = works(), row = w => ({ kind: "work", name: w.slug, label: w.name });
  return ws.filter(w => !w.hidden && m(w.slug, w.name)).map(row)
    .concat(m("general", "General") ? [{ kind: "general", name: "general", label: "General" }] : [])
    .concat(q ? ws.filter(w => w.hidden && m(w.slug, w.name)).map(w => ({ ...row(w), hidden: true })) : []);
}
const caretOf = ta => ta.selectionStart ?? ta.value.length;
function panelHtml(c) {
  const p = state.panel;
  if (!p) return "";
  const rows = panelRows(c), mk = Math.min(p.mark, rows.length - 1);
  // In a Direct box a line, not a control, points elsewhere; letters that match only another role show it alone.
  const only = p.kind === "role" && directRole(c) ? `<li class="note">For another role, start a thread in a channel.</li>` : "";
  if (p.kind === "role") return `<ul class="picker" aria-label="Roles">${rows.map((r, i) =>
    `<li><button type="button" class="tagit${i === mk ? " marked" : ""}" data-tag="${esc(r.name)}"${i === mk ? ' aria-current="true"' : ""}>${mark(r.name, true)}${esc(r.label)}</button><button type="button" class="ccit" data-cc="${esc(r.name)}" aria-label="Copy ${esc(r.label)} in">Copy</button></li>`).join("")
    || (only ? "" : `<li class="ph">No role by that name</li>`)}${only}</ul>`;
  return `<ul class="picker" aria-label="Channels">${rows.map((r, i) =>
    `<li><button type="button" class="tagit${i === mk ? " marked" : ""}" data-chan="${esc(r.kind === "general" ? "" : r.name)}"${i === mk ? ' aria-current="true"' : ""}>#${esc(r.kind === "general" ? "general" : r.name)} <span class="lbl">${esc(r.label)}${r.hidden ? ", hidden" : ""}</span></button></li>`).join("")
    || `<li class="ph">No channel by that name</li>`}</ul>`;
}
/* The input event (not a key handler, so dictation and paste are untouched): moves the picks with the edit, opens a
   panel on a typed @ (and # in a new thread), narrows it, and picks a whole name typed and followed by a space. */
function boxInput(ta, data, inputType) {
  const k = ta.dataset.draft, c = composerCtx(), was = boxOf(k), caret = caretOf(ta);
  const e = editOf(was.text, ta.value, caret);
  let b = { text: ta.value, picks: shiftPicks(was.picks, e) };
  let p = state.panel;
  if (p) { const at = shiftPos(p.at, 1, e); p = at == null ? null : { ...p, at }; }
  // A paste or a drop is plain text: it opens no panel.
  const ch = /^insertFrom/.test(inputType || "") ? null : data === "@" ? "role" : data === "#" && c.isNew ? "chan" : null;
  if (ch && caret > 0 && b.text[caret - 1] === data) p = { kind: ch, at: caret - 1, mark: 0 };
  if (p) {
    const q = b.text.slice(p.at + 1, caret);
    if (b.text[p.at] !== (p.kind === "role" ? "@" : "#") || caret <= p.at) p = null;
    else if (/\s/.test(q)) {
      const m = /^(\S+) $/.exec(q), name = m && m[1];
      // A channel: the marked row when its slug is the name typed (a channel whose slug is general, marked, is
      // that channel), else the channel of that slug.
      const rows = m && p.kind === "chan" ? rowsFor(c, "chan", name) : [], marked = rows[Math.min(p.mark, rows.length - 1)];
      const hit = !m ? null : p.kind === "role" ? (roles().includes(name) && mayName(c, name) ? { kind: "tag", name } : null)
        : marked && marked.name === name ? { kind: marked.kind, name }
        : name === "general" ? { kind: "general", name } : workOf(name) ? { kind: "work", name } : null;
      if (hit) {
        const r = addPick(b, hit, p.at, null, true);
        b = r.box;
        if (b.text !== ta.value) { ta.value = b.text; if (ta.setSelectionRange) ta.setSelectionRange(r.caret, r.caret); }
      }
      p = null;
    } else if (p.mark && q !== state.panelQ) p = { ...p, mark: 0 };
    state.panelQ = q;
  }
  state.panel = p;
  saveBox(k, b);
  syncComposer();
}
/* Writes a pick over [from, to) of the text, then takes out what it replaces: the same role picked the other way, or
   another channel, with the space after it. `typed`: the name and its space are in the text already. Gives the box and
   where the cursor goes, after the pick and its space. */
function addPick(b, p, from, to, typed) {
  if (!typed) b = spliceBox(b, from, to, pickText(p) + " ");
  b = { text: b.text, picks: b.picks.filter(x => x.at !== from).concat({ ...p, at: from, me: true }) };
  const clash = x => !x.me && (isChan(p) ? isChan(x) : !isChan(x) && x.name === p.name && x.kind !== p.kind);
  for (let x; (x = b.picks.filter(clash).sort((u, v) => v.at - u.at)[0]);) {
    const end = x.at + pickText(x).length, ok = whole(b.text, x);
    b = { text: b.text, picks: b.picks.filter(y => y !== x) };
    if (ok) b = spliceBox(b, x.at, end + (b.text[end] === " " ? 1 : 0), "");
  }
  const me = b.picks.find(x => x.me);
  return { box: { text: b.text, picks: b.picks.map(({ me: _, ...x }) => x) }, caret: me.at + pickText(p).length + 1 };
}
/* A press on a row, or Enter on the marked one: the pick replaces the @ or # and the letters after it. */
function pickRow(p) {
  const ta = $("#reply-text");
  if (!ta) return;
  const k = ta.dataset.draft, caret = caretOf(ta), pan = state.panel;
  const b = { text: ta.value, picks: boxOf(k).picks };
  const from = pan && pan.at < caret && b.text[pan.at] === (pan.kind === "role" ? "@" : "#") ? pan.at : caret;
  const r = addPick(b, p, from, caret, false);
  ta.value = r.box.text;
  if (ta.setSelectionRange) ta.setSelectionRange(r.caret, r.caret);
  state.panel = null;
  saveBox(k, r.box);
  syncComposer();
  ta.focus();
}
function panelKey(act) {
  const c = composerCtx(), rows = panelRows(c), p = state.panel;
  if (!p) return;
  if (act === "panelpick") { const r = rows[Math.min(p.mark, rows.length - 1)]; if (r) pickRow({ kind: r.kind, name: r.name }); else { state.panel = null; syncComposer(); } return; }
  if (!rows.length) return;
  state.panel = { ...p, mark: (Math.min(p.mark, rows.length - 1) + (act === "panelnext" ? 1 : rows.length - 1)) % rows.length };
  syncComposer();
}
/* The composer's parts that change while the owner types: the quoted post, the panel, the line under the box.
   The box itself is drawn once per thread, so a redraw never touches what is being typed. */
function composerTop(c) {
  const t = c.thread;
  let h = "";
  const sel = state.sel != null && (t ? t.posts : []).find(p => p.id === state.sel);
  if (sel) h += `<div class="quote quoting"><span>Replying to ${esc(quoteLine(sel))}</span><button type="button" class="x" data-unsel aria-label="Stop quoting">×</button></div>`;
  return h + boxFilesHtml(c) + panelHtml(c);
}
function composerFoot(c) {
  const t = c.thread, u = unsure[c.id];
  const maybe = !u ? "" : u.reading ? `<p class="unsure">Checking whether it sent…</p>` : `<p class="unsure">This may not have sent.</p>`;
  if (c.isNew) return `${maybe}<p class="starts" hidden></p>`;
  const { tags, cc } = namesOf(boxFor(c, boxOf(c.id)));
  const line = startsLine(t ? t.reading : [], tags, cc);
  const hint = t && t.reading.length ? `${andList(t.reading.map(r => nameOf(r.role)))} ${t.reading.length > 1 ? "are" : "is"} reading now.` : "";
  return `${maybe}<p class="starts"${line ? "" : " hidden"}>${esc(line)}</p>${hint ? `<p class="hint">${esc(hint)}</p>` : ""}`;
}
const sendLabel = () => state.pick ? "Send answer" : "Send";
function composerHtml(c) {
  dropOthers(c);
  const notice = c.thread && !c.thread.members.includes(OWNER) ? `<p class="notice">Writing here adds you to this thread.</p>` : "";
  const label = c.isNew ? "The first message" : c.thread && c.thread.state === "closed" ? "Write in this thread, which reopens it" : c.thread && !c.thread.members.includes(OWNER) ? "Write in this thread, which adds you to it" : c.direct ? `Write to ${nameOf(c.direct)}` : c.channel ? `Start a thread in ${chatTitle()}` : "Write in this thread";
  return `<form class="composer" data-composer="${esc(c.id)}" onsubmit="return false">${c.isNew ? "" : newButton()}${notice}<div class="ctop">${composerTop(c)}</div>
    <div class="row"><button type="button" class="attach" data-attach><span class="lbl">Attach</span></button><label hidden>Attach files<input type="file" id="attach-input" multiple></label>
    <textarea id="reply-text" rows="2" data-draft="${esc(c.id)}" aria-label="${esc(label)}" aria-describedby="cfoot" placeholder="${c.isNew ? "Message, # a channel, or @ a role" : "Message, or @ a role"}">${esc(draft.get(c.id))}</textarea>
    <button type="button" class="send" data-send="${esc(c.id)}"${held(c.id) ? " disabled" : ""}>${sendLabel()}</button></div><div class="cfoot" id="cfoot" aria-live="polite">${composerFoot(c)}</div></form>`;
}
/* Redraws the composer's changing parts, leaving the box and what is typed in it alone. */
function syncComposer() {
  const f = $("#thread .composer");
  if (!f) return;
  const c = composerCtx();
  dropOthers(c);
  f.querySelector(".ctop").innerHTML = composerTop(c);
  f.querySelector(".cfoot").innerHTML = composerFoot(c);
  const b = f.querySelector("[data-send]");
  b.textContent = sendLabel(); b.disabled = held(c.id);
  fitBox();
}
function composerCtx() {
  const o = state.open;
  if (o && o.kind === "new") return { id: "new", isNew: true };
  if (o && o.kind === "topic") return { id: String(o.id), thread: data[`topics/${o.id}`] };
  if (state.view.startsWith("dm/")) return { id: `dm.${state.view.slice(3)}`, direct: state.view.slice(3) };
  // A channel's box starts a thread in it: a piece of work's sets `work`; General's goes as a new thread with no channel picked.
  if (state.view.startsWith("w/")) return { id: `chan.${state.view.slice(2)}`, channel: true, work: state.view.slice(2) };
  if (state.view === "general") return { id: "general", channel: true, work: null };   // not chan.general: a piece of work may be called general
  return { id: "none" };
}
const BACK = `<button type="button" class="back" data-back aria-label="Back">Back</button>`;
/* The owner's part in an open park thread they owe: end the park or hand it to a role. Redrawn on each poll, so it goes
   when the park is moved or ended elsewhere. A workflow_edit park offers no bare continue, which yardd would refuse
   (park_offer, t-618): one on a held push sends it back with a ruling; one a close opened is only handed on (D-618-1); one recorded before the remote head was kept is only handed on too. */
function parkBar(t) {
  if (t.kind !== "park" || !t.ticket || t.state !== "open" || !t.owes.includes(OWNER)) return "";
  const id = esc(t.id), k = esc(t.ticket), hand = "Hand to a role: the stop and this thread go to the role you pick, with your reason.";
  const button = (label, data) => ` <button type="button" class="send" data-unpark="${id}"${data}>${label}</button>`;
  const [say, more] = t.park_offer === "push"
    ? [`${k} cannot simply continue: the push changes a workflow, which needs the workflows permission, and no push of it is recorded yet. Send back without the workflow change: it runs again with your ruling, to make the change without editing the workflow. ${hand}`, button("Send back without the workflow change", ` data-ruling="1"`)]
    : t.park_offer === "unknown"
      ? [`${k} cannot simply continue: the push changes a workflow, which needs the workflows permission. The park was recorded before yardd kept the remote branch's head, so it cannot be sent back either: a holder of the permission pushes the held head and then unparks. ${hand}`, ""]
      : t.park_offer === "close"
      ? [`${k} cannot simply continue: the close's save changes a workflow, which needs the workflows permission. A holder of it pushes the commit to refs/yard/closed/${k} and then unparks. ${hand}`, ""]
      : [`${k} is stopped. Let it continue: it runs again from where it stopped, with your note if you give one. ${hand}`, button("Let it continue", "")];
  return `<div class="archbar"><p>${say}</p>
    <span><button type="button" class="new" data-parkmove="${id}">Hand to a role</button>${more}</span></div>`;
}
/* The thread's first block: "About <ticket>." and the "Continues" and "Continued in" lines, when the thread has them
   (Amendment 2026-12-07 (19)). The title, the place and the members are the bar's. */
function threadIntro(t) {
  const lines = (t.ticket ? `<p class="where">About <a href="#${esc(state.view)}/t/${esc(t.ticket)}">${esc(t.ticket)}</a>.</p>` : "")
    + (t.continues ? `<p class="where">Continues <a href="#${esc(state.view)}/topic/${esc(t.continues.id)}">${esc(t.continues.title)}</a>.</p>` : "")
    + (t.continued_in || []).map(c => `<p class="where">Continued in <a href="#${esc(state.view)}/topic/${esc(c.id)}">${esc(c.title)}</a>.</p>`).join("");
  return lines ? `<div class="intro" id="thread-intro">${lines}</div>` : "";
}
/* The first block, the summary when shown, the posts with their day lines, then the activity line after the last post. */
const threadPosts = t => threadIntro(t) + summaryHtml(t) + postsHtml(threadCtx(t)) + activityFoot(t.activity);
function topicView(t) {
  if (t.state === "closed") state.pick = null;   // a done thread's question has no buttons, so a pick made before the close is not an answer to send
  const posts = threadPosts(t);
  // A done thread keeps its box: the owner's reply reopens it (Amendment 2026-12-06 (10)).
  return `${threadHead(t, BACK)}<div class="posts" id="posts">${posts}</div><div id="parkbar">${parkBar(t)}</div>${composerHtml({ id: String(t.id), thread: t })}`;
}
function newThreadView() {
  const c = state.continues;
  return `<header><div><h2>${BACK}New thread</h2></div></header>
    <div class="posts">${c ? `<div class="quote">Continues “${esc(c.title)}”</div>` : ""}<p class="event first">Write the first message.</p></div>${composerHtml({ id: "new", isNew: true })}`;
}
/* Roles arrive with nav, which may be after the form is drawn: fill the keeper menu without touching its value or the fields. */
function fillKeepers() {
  const sel = $("#nw-keeper"), k = roles();
  if (!sel || sel.dataset.n === String(k.length)) return;
  const v = sel.value;
  sel.innerHTML = keeperOptions(k); sel.dataset.n = String(k.length);
  sel.value = v;
}
const keeperOptions = k => `<option value="">Pick a role</option>${k.map(r => `<option value="${esc(r)}">${esc(nameOf(r))}</option>`).join("")}`;
const STREAM_LINE = "Opening it asks you to confirm. A standing channel is never removed.";
function newWorkView(stream) {
  const k = roles();
  return `<header><div><h2>${BACK}<span id="nw-title">${stream ? "New standing channel" : "New channel"}</span></h2><p class="where">Something that ends, such as a design being built. It holds threads.</p></div></header>
    <form class="formbody" id="form-work" onsubmit="return false">
      <div class="field"><label for="nw-name">Name</label><input type="text" id="nw-name" maxlength="140" required></div>
      <div class="field"><label for="nw-scope">Scope <span class="note">One line saying what belongs in it.</span></label><input type="text" id="nw-scope" maxlength="140" required></div>
      <div class="field"><label class="toggle"><input type="checkbox" role="switch" class="switch" id="nw-stream" data-stream${stream ? " checked" : ""}>Standing channel</label>
        <span class="note">A flow of like threads that never ends, such as flaky tests. Its threads stay out of your lists unless one needs you.</span></div>
      <div class="field" id="nw-keeper-field"${stream ? "" : " hidden"}><label for="nw-keeper">Keeper <span class="note">The role that looks after its threads, and moves one out when it stops being routine.</span></label>
        <select id="nw-keeper" data-n="${k.length}"${stream ? "" : " disabled"}>${keeperOptions(k)}</select></div>
      <p class="formline q" id="nw-line"${stream ? "" : " hidden"}>${stream ? STREAM_LINE : ""}</p>
      <button type="button" class="send" id="nw-send" data-open-work>${stream ? "Open standing channel" : "Open"}</button>
    </form>`;
}
/* full: rebuild the whole column. A poll never redraws over text the owner is typing: in a thread it redraws the header and posts and leaves the composer alone. */
function renderOpen(full) {
  const o = state.open, col = $("#thread");
  if (o) col.dataset.pane = "";
  if (!o) { if (!pane()) col.innerHTML = `<p class="placeholder">Pick a thread to read it.</p>`; else if (!full) renderPane(); return; }
  if (o.kind === "new") {   // only a navigation redraws it; a poll fills in the keeper list and leaves the fields as typed
    if (full) { col.innerHTML = o.id === "thread" ? newThreadView() : newWorkView(o.id === "stream"); fitBox(); }
    else if (o.id !== "thread") fillKeepers();
    else syncComposer();   // nav may have just brought the roles and channels the panel lists
    return;
  }
  if (o.kind === "s") { renderRun(full); return; }
  const [name, ...more] = openSources(), v = data[name];
  if (o.kind === "topic") {
    markSeen();
    const shown = col.querySelector("#posts"), box = col.querySelector("#reply-text"), skey = `topic:${o.id}`, was = standBefore(skey);
    if (!full && v && shown && box && col.dataset.state === v.state && col.dataset.topic === String(v.id)) {
      const regions = [col.querySelector("header"), shown], key = focusKey(regions);
      col.querySelector("header").outerHTML = threadHead(v, BACK);
      shown.innerHTML = threadPosts(v);
      const bar = col.querySelector("#parkbar");
      if (bar) bar.innerHTML = parkBar(v);
      syncComposer();
      restoreFocus(key, [col]);
      standAfter(skey, topicSnap(v), was);
      syncBar();
      jumpTo();
      return;
    }
    const typing = [...document.querySelectorAll("#thread textarea")].some(x => x === document.activeElement);
    if (!full && typing && v && col.dataset.state === v.state) return;
    col.dataset.state = v ? v.state : ""; col.dataset.topic = v ? String(v.id) : "";
    col.innerHTML = v ? topicView(v) : `<header><div><h2>${BACK}Thread</h2></div></header>${failed(name)}`;
    fitBox();
    if (v) standAfter(skey, topicSnap(v), was);
    syncBar();
    jumpTo();
    return;
  }
  const regions = [col], key = focusKey(regions);
  const body = !v ? failed(name) : o.kind === "t" ? ticketView(v, more.map(n => data[n])) : roleView(v, data[more[0]], data[more[1]]);
  col.innerHTML = `<header><div><h2>${BACK}${esc(o.kind === "t" ? o.id : nameOf(o.id))}</h2></div></header><div class="screen">${body}</div>`;
  restoreFocus(key, regions);
}

/* ---------- routing ----------
   The hash names the view and the open item: #inbox (#needs opens it too), #w/eval/topic/1, #general/new/thread, #dm/design/r/design.
   Every change goes through it, so a reload or a pasted link restores the view and Back works. */
const VIEWS = ["inbox", "general", "system", "settings", "all", "search", "hidden"];
const KINDS = ["topic", "new", "t", "r", "s"];
function parseRoute(hash) {
  // ?solo=1 after the route: the open thread by itself (Amendment 2026-12-07 (20), "The thread by itself").
  const [path, query = ""] = String(hash || "").replace(/^#\/?/, "").split("?");
  const solo = new URLSearchParams(query).get("solo") === "1";
  const r = parsePath(path);
  return solo && r.open && r.open.kind === "topic" ? { ...r, solo: true } : r;
}
function parsePath(path) {
  const parts = path.split("/");
  let view = parts[0] === "needs" ? "inbox" : parts[0], rest = parts.slice(1);   // Inbox replaces Needs you (Amendment 23)
  if ((view === "w" || view === "dm") && parts[1]) { view = `${view}/${parts[1]}`; rest = parts.slice(2); }
  if (!VIEWS.includes(view) && !/^(w|dm)\/[^/]+$/.test(view)) return { view: "inbox", open: null };
  try { view = decodeURIComponent(view); } catch { return { view: "inbox", open: null }; }
  const [kind, ...id] = rest;
  // A Settings row's own screen: #settings/<row>, as #settings/models or #settings/passkey/3 (Amendment 13).
  if (view === "settings" && kind && !KINDS.includes(kind)) return { view, open: null, row: rest.join("/") };
  let open = null;
  if (KINDS.includes(kind) && id.length && id[0]) { try { open = { kind, id: decodeURIComponent(id.join("/")) }; } catch { /* a bad escape: nothing open */ } }
  // A post's address: the thread's, with /post/<id> after it (Amendment 2026-12-07 (20), "Copy link").
  if (open && kind === "topic" && id.length === 3 && id[1] === "post" && /^\d+$/.test(id[2])) { try { open = { kind, id: decodeURIComponent(id[0]), post: Number(id[2]) }; } catch { open = null; } }
  // A session run's page, at one event: #<view>/s/<run>/event/<n> (Amendment 26).
  if (open && kind === "s") open = /^\d+$/.test(id[0]) && (id.length === 1 || (id.length === 3 && id[1] === "event" && /^\d+$/.test(id[2]))) ? { kind, id: id[0], ...(id.length === 3 ? { event: Number(id[2]) } : {}) } : null;
  if (open && open.kind === "new" && !["thread", "work", "stream"].includes(open.id)) open = null;
  return { view, open };
}
const enc = v => v === "needs" ? "inbox" : v.split("/").map(encodeURIComponent).join("/");
const routeOf = (view, o, solo = state.solo, post = false) => o ? `${enc(view)}/${o.kind}/${encodeURIComponent(o.id)}${o.kind === "s" && o.event != null ? `/event/${o.event}` : ""}${post && o.kind === "topic" && o.post != null ? `/post/${o.post}` : ""}${solo && o.kind === "topic" ? "?solo=1" : ""}` : enc(view);
function navigate(view, open, solo = state.solo) {
  const h = routeOf(view, open, solo);
  if (location.hash.replace(/^#/, "") === h) applyRoute(parseRoute(h)); else location.hash = h;
}
/* The same address with a change that adds no step to Back: the thread by itself, or not. */
function replaceRoute(h) {
  if (location.hash.replace(/^#/, "") === h) applyRoute(parseRoute(h));
  else if (typeof location.replace === "function") location.replace(`#${h}`);
  else { location.hash = h; applyRoute(parseRoute(h)); }   // a page with no replace (the stub page in app.test.js) fires no hashchange
}
function applyRoute({ view, open, solo = false, row = null }) {
  closeMenu(false);
  // System draws no thread, but its address keeps one: #system/topic/10 (with ?solo=1 when it was by itself) shows System,
  // and the thread, in the state it was, opens again when another place is picked.
  state.kept = view === "system" && open && open.kind === "topic" ? { open, solo } : null;
  if (state.kept) { open = null; solo = false; }
  // The thread stays by itself until it is closed (Amendment 2026-12-09 (23), "The thread card"): a link to another thread
  // keeps it so, and the address is made to say so; closing it ends it, and so does Collapse on the same thread.
  const was = state.open, other = !was || was.kind !== (open && open.kind) || String(was.id) !== String(open && open.id);
  const wasSolo = state.solo, keepSolo = !!open && open.kind === "topic" && (solo || (state.solo && !!was && other));
  state.solo = keepSolo;
  if (keepSolo && !solo) { replaceRoute(routeOf(view, open, true, true)); return; }
  state.jump = null;   // set at the end: the first drawing below opens the thread at its newest post
  const viewChanged = view !== state.view, rowChanged = row !== state.row;
  state.row = row;
  if (rowChanged && !viewChanged) window.scrollTo(0, 0);
  if (viewChanged && view === "search") search.from = state.view;   // Escape goes back here
  if (viewChanged) { state.view = view; window.scrollTo(0, 0); resetChatOlder(); resetListOlder(); }
  const o = state.open, same = open && o && o.kind === open.kind && String(o.id) === String(open.id);
  if (viewChanged || !same) { stand.key = null; stand.behind = false; }
  if (!same) {
    const had = o;
    state.open = open; state.full = null;
    if (open && open.kind === "topic") delete told[open.id];   // a sign-in refused earlier is asked again when the thread is opened again
    if (!open || !had || had.kind !== open.kind || String(had.id) !== String(open.id)) resetComposer(open);
    older.length = 0; older.next = undefined; older.start = undefined;
    renderOpen(true);
    syncLock();
    fitBox();   // on the phone the column was hidden while renderOpen drew it, so a restored draft is sized only now
    const col = $("#thread");
    if (open) col.scrollTop = 0;
    if (open && !wide()) { const b = col.querySelector("[data-back]"); if (b) b.focus({ preventScroll: true }); }
    const v = open && open.kind === "topic" ? data[`topics/${open.id}`] : null;
    if (v) standAfter(`topic:${open.id}`, topicSnap(v), null);   // now that the thread is shown, open it at its newest post
  }
  if (viewChanged || !same) { render(); refresh(); }
  else if (rowChanged) render();
  else if (wasSolo !== state.solo) { render(); renderOpen(false); const b = $("#thread [data-solo]"); if (b) b.focus({ preventScroll: true }); }
  if (!open && pane()) renderPane();
  if (open && open.kind === "topic" && open.post != null) { state.jump = { topic: String(open.id), post: open.post }; jumpTo(); }
  if (open && open.kind === "s" && open.event != null) { runJump = { run: String(open.id), n: open.event }; jumpRun(); }
  if (view === "search" && viewChanged && !open) { const b = $("#sq"); if (b) b.focus(); }
}
/* A new open item starts with nothing quoted or answered and no panel open; its box keeps its draft and the draft's picks.
   A new thread starts where it was opened (startNew). */
function resetComposer(open) {
  state.sel = null; state.pick = null; state.panel = null; state.unfolded.clear();
  if (open && open.kind === "new") { if (open.id !== "work") startNew(); } else state.continues = null;
}
window.addEventListener("hashchange", () => applyRoute(parseRoute(location.hash)));

/* ---------- System, the ticket page and the role sheet (reached by links) ---------- */
/* Each card or line whose field yardd does not serve is left out. */
const PASSKEY_KIND = { built_in: "Built into this kind of device", separate: "Separate key or another device", unknown: "Not recorded" };
const plural = (n, one, many) => `${n} ${n === 1 ? one : many}`;
function pausedBy(l) {
  const who = l.paused_by === OWNER ? "You paused it" : l.paused_by === "red-main" ? "A red main branch paused it" : `${cap(l.paused_by || "someone")} paused it`;
  return `${who}${l.since != null ? ` at ${hm(l.since)}` : ""}${l.reason ? `: “${esc(l.reason)}”` : "."}`;
}
/* Each role's misses against its posts in the last 7 days, by the role and by others; a role whose days did not load is left out. */
function missRows() {
  return (data.roles ? data.roles.roles : []).filter(r => r.name !== OWNER && data[missSource(r.name)]).map(r => {
    const days = data[missSource(r.name)].days;
    return { role: r.name, by_role: days.reduce((n, x) => n + x.misses_by_role, 0), by_others: days.reduce((n, x) => n + x.misses_by_others, 0) };
  });
}
/* One answer a role recorded in the owner's name (identities.md section 4a): the words, who recorded it and when it was
   said; what was asked, what it covers and its life; and the buttons its state allows. One that is pending waits for
   "Confirm"; one that holds can be retracted or ended; one that neither holds nor waits has no button. */
const LIFE_STATE = { pending: "Waits for you to confirm it.", holds: "Holds.", used: "Used.", expired: "Expired.", ended: "Ended.", replaced: "A later answer replaced it.", retracted: "You said it was not what you said." };
function lifeWords(a) {
  if (a.life === "until") return `Until ${when(a.until)}`;
  if (a.life === "standing") return a.ends_when ? `Standing, until ${a.ends_when}` : "Standing, until it is ended";
  return "Once";
}
function answerRow(a) {
  const state = a.state || (a.retracted ? "retracted" : a.holds ? "holds" : "replaced");
  const terms = [a.asked != null ? `<dt>Asked</dt><dd>${esc(a.asked)}</dd>` : "", a.covers != null ? `<dt>Covers</dt><dd>${esc(a.covers)}</dd>` : "",
    `<dt>Lasts</dt><dd>${esc(lifeWords(a))}</dd>`, a.keep_list ? `<dt>Keep-list</dt><dd>${esc(a.keep_list)}</dd>` : "",
    (a.for || []).length ? `<dt>For</dt><dd>${esc(andList(a.for.map(nameOf)))}</dd>` : ""].join("");
  const retract = `<button type="button" class="new" data-retract="${esc(a.decision)}" aria-label="Not what I said: ${esc(a.text)}">Not what I said</button>`;
  const buttons = state === "pending" ? `<button type="button" class="send" data-confirm-answer="${esc(a.decision)}" aria-label="Confirm: ${esc(a.text)}">Confirm</button>${retract}`
    : state === "holds" ? `${retract}<button type="button" class="new" data-end-answer="${esc(a.decision)}" aria-label="End: ${esc(a.text)}">End</button>` : "";
  const thread = a.topic != null ? `, <a href="#system/topic/${esc(a.topic)}">in its thread</a>` : "";
  if (state === "pending") return confirmCard(a, buttons, thread);
  return `<li data-state="${esc(state)}">${mdHtml(a.text, null, "said")}<p>Recorded by ${esc(nameOf(a.role))}, said ${when(a.said_at)}${thread}. ${LIFE_STATE[state] || ""}</p>
      <dl>${terms}</dl>${buttons ? `<div class="linkrow">${buttons}</div>` : ""}</li>`;
}
/* A worker host's token, as GET /api/system gives it when it needs saying. */
function workerTokenLine(t) {
  if (t.state === "not_issued") return "Worker token not issued";
  if (t.state === "expires_soon") return `Worker token expires in ${Number(t.days)} days`;
  return "Worker token expired";
}
/* The confirm card, for a pending record (console-api.md Amendment (8), D-284-1): five facts and no title. What was asked
   leads; then the owner's words as recorded, what it covers, how long it lasts and the role that recorded it. A keep-list
   item ends the covers line ("<covers>. Keep list: <item>."); with none, nothing is drawn for it. */
function confirmCard(a, buttons, thread) {
  const covers = [a.covers != null ? `${String(a.covers).trim().replace(/\.$/, "")}.` : "", a.keep_list ? `Keep list: ${a.keep_list}.` : ""].filter(Boolean).join(" ");
  return `<li data-state="pending" class="confirm">${a.asked != null ? `<p class="asked">${esc(a.asked)}</p>` : ""}${mdHtml(a.text, null, "said")}
      <dl class="kv"><dt>Covers</dt><dd>${esc(covers || "What was asked.")}</dd><dt>Lasts</dt><dd>${esc(lifeWords(a))}</dd><dt>Recorded by</dt><dd>${esc(nameOf(a.role))}, said ${when(a.said_at)}${thread}</dd></dl>
      <div class="linkrow">${buttons}</div></li>`;
}
/* System's notifications card: the devices, and the key's fingerprint and when it was made, as yardd gives and logs them,
   so a new key, which ends every subscription, is seen. */
function pushCard(p) {
  if (!p) return `<div><h3>Notifications</h3>${failed("push")}</div>`;
  const made = Date.parse(p.key_made_at);
  return `<div><h3>Notifications</h3><p>${p.devices.length ? `On for ${plural(p.devices.length, "device", "devices")}.` : "Off on every device."}</p>${p.app_key_refused ? `<p class="bad" id="push-app-off">${esc(p.app_off)}</p>` : ""}
    <dl><dt>Key</dt><dd><code id="push-fingerprint">${esc(p.key_fingerprint)}</code></dd><dt>Made</dt><dd>${Number.isNaN(made) ? esc(p.key_made_at) : `${esc(day(made))}, ${hm(made)}`}</dd></dl>
    <button type="button" class="new" data-push="sheet">Notifications</button></div>`;
}
/* System's builds card (repos.md section 6): one row per repo and host with a build in the last 7 days. A pair reads
   "median / p90" (peak memory "median / most"), units in the heading; a figure with no data shows "–". */
function buildsCard(rows) {
  const n = v => v == null ? "–" : String(Number(v)), pair = (a, b) => a == null && b == null ? "–" : `${n(a)} / ${n(b)}`;
  const head = ["Repo", "Host", "Checks per ticket, mean / p90", "Check, min", "Base run, min", "Slots busy, %", "Slot wait, min", "Peak memory, GB, median / most", "Slot directories, GB", "Job builds, count / slot min", "Stale-cache passes", "Worktree builds, GB, median / most"];
  const row = r => [esc(r.repo), esc(cap(r.host)),
    r.checks_per_ticket ? pair(r.checks_per_ticket.mean, r.checks_per_ticket.p90) : "–",
    r.check_minutes ? pair(r.check_minutes.median, r.check_minutes.p90) : "–",
    r.check_minutes ? pair(r.check_minutes.base_median, r.check_minutes.base_p90) : "–",
    n(r.slot_busy_pct),
    r.slot_wait_minutes ? pair(r.slot_wait_minutes.median, r.slot_wait_minutes.p90) : "–",
    r.build_peak_mem_gb ? pair(r.build_peak_mem_gb.median, r.build_peak_mem_gb.max) : "–",
    (r.slot_dir_gb || []).length ? r.slot_dir_gb.map(s => `${esc(s.dir)} ${n(s.gb)}`).join(", ") : "–",
    r.job_builds ? pair(r.job_builds.count, r.job_builds.slot_minutes) : "–", n(r.cache_suspect), r.worktree_build_gb ? pair(r.worktree_build_gb.median, r.worktree_build_gb.max) : "–"];
  return `<div class="wide"><h3>Builds, last 7 days</h3>${rows.length ? `<table><thead><tr>${head.map(h => `<th>${h}</th>`).join("")}</tr></thead><tbody>${rows.map(r => `<tr>${row(r).map(c => `<td>${c}</td>`).join("")}</tr>`).join("")}</tbody></table>` : "<p>No checks in the last 7 days</p>"}</div>`;
}
function systemHtml(d) {
  const l = d.launching, on = l.on, held = d.hosts.reduce((n, h) => n + h.lanes_held_parked, 0), merged = data.nav ? data.nav.merged_today : null;
  const cards = [];
  if (merged != null) cards.push(`<div><h3>Today</h3><p class="big">${Number(merged)}</p><p>merged.${d.merging ? ` ${d.merging.now} ${d.merging.now === 1 ? "is" : "are"} merging now, ${d.merging.waiting} ${d.merging.waiting === 1 ? "is" : "are"} waiting on CI.` : ""}</p></div>`);
  cards.push(`<div><h3>Main branch</h3><dl>${d.mains.map(m => `<dt>${esc(m.repo)}</dt><dd class="${m.state === "red" ? "bad" : ""}">${esc(m.state)}</dd>`).join("")}</dl>${d.mains.filter(m => m.note).map(m => `<p class="mnote">${esc(cap(m.repo))}: ${esc(m.note)}</p>`).join("")}</div>`);
  cards.push(`<div><h3>Workers</h3><dl>${d.hosts.map(h => `<dt>${esc(cap(h.name))}, busy</dt><dd>${h.lanes_busy} of ${h.lanes}</dd>${(h.past || []).length ? `<dt>${esc(cap(h.name))}, takes no work</dt><dd class="bad">past its ${esc(h.past.join(" and "))} floor</dd>` : ""}${h.worker && h.worker.refused ? `<dt>${esc(cap(h.name))}, worker refused</dt><dd class="bad">${esc(h.worker.refused)}</dd>` : ""}${h.worker_token ? `<dt>${esc(cap(h.name))}, worker token</dt><dd class="${h.worker_token.state === "expired" ? "bad" : ""}">${workerTokenLine(h.worker_token)}</dd>` : ""}${h.serves_none ? `<dt>${esc(cap(h.name))}, takes nothing</dt><dd class="bad">${esc(h.serves_none)}</dd>` : ""}`).join("")}${d.stuck != null ? `<dt>Stuck over an hour</dt><dd class="${d.stuck ? "bad" : ""}">${d.stuck}</dd>` : ""}</dl></div>`);
  if (d.repo_hosts) cards.push(buildsCard(d.repo_hosts));
  if (d.waiting) {
    // Ready tickets waiting for a lane wait on no one: this card leaves them out.
    const on = d.waiting.filter(w => w.kind !== "ready"), by = k => on.filter(w => w.kind === k).length;
    cards.push(`<div><h3>Waiting on someone</h3><dl><dt>On you</dt><dd>${by(OWNER_KIND)}</dd><dt>On a role</dt><dd>${by("role")}</dd><dt>On a blocker</dt><dd>${by("blocker")}</dd></dl>
      ${on.length ? `<ul class="waits">${on.map(w => `<li><a href="#system/t/${esc(w.ticket)}">${esc(w.title)}</a>: ${w.kind === OWNER_KIND ? "on you" : w.kind === "blocker" ? `blocked by ${esc(w.on)}` : `on ${esc(w.on)}`}, since ${hm(w.since)}</li>`).join("")}</ul>` : ""}</div>`);
  }
  const waits = d.conditions || [];
  cards.push(`<div><h3>Waits that clear by themselves</h3>${waits.length ? `<ul class="waits">${waits.map(c => `<li>${esc(c.name)}: ${plural(c.tickets.length, "ticket waits", "tickets wait")} since ${hm(c.since)}; ${c.alerted ? `${esc(cap(c.role))} was told` : "no alert yet"}.${c.detail ? ` ${esc(c.detail)}` : ""}</li>`).join("")}</ul>` : "<p>None.</p>"}</div>`);
  const misses = missRows();
  if (misses.length) cards.push(`<div><h3>Misses marked, last 7 days</h3><table><thead><tr><th>Role</th><th>By the role</th><th>By others</th></tr></thead><tbody>${misses.map(m => `<tr><td>${esc(nameOf(m.role))}</td><td>${m.by_role}</td><td>${m.by_others}</td></tr>`).join("")}</tbody></table></div>`);
  const rounds = data[ROUNDS];
  if (rounds) cards.push(`<div><h3>Fix rounds by cause, last 7 days</h3>${rounds.by_cause.length ? `<table><thead><tr><th>Cause</th><th>Rounds</th><th>Share</th></tr></thead><tbody>${rounds.by_cause.map(c => `<tr><td>${esc(causeWords(c.cause))}</td><td>${Number(c.rounds).toFixed(1)}</td><td>${Number(c.share)}%</td></tr>`).join("")}</tbody></table>` : `<p>${noCauses(rounds)}</p>`}<p class="note">Over ${plural(rounds.tickets, "ticket", "tickets")} merged.</p></div>`);
  if (rounds) cards.push(heldCard(rounds));
  if (rounds) cards.push(blockedCard(rounds));
  if (rounds) cards.push(parksCard(rounds));
  cards.push(`<div><h3>Subscriptions</h3>${d.quota.length ? d.quota.map(q => `<p>${esc(q.name)}: ${Number(q.left)}% left. ${esc(q.reset)}</p>`).join("") : "<p>Not known.</p>"}</div>`);
  cards.push(`<div><h3>Store</h3><p>${d.backup.last_at ? `Last backup ${hm(d.backup.last_at)} to ${esc(d.backup.target)}.` : "No backup yet."}</p></div>`);
  const answers = d.recorded_answers || [], waiting = answers.filter(a => a.state === "pending").length;
  cards.push(`<div class="wide"><h3>Answers recorded for you</h3><p>What roles recorded in your name: each that still holds or waits for you, whatever its age, and the rest from the last 30 days. ${waiting ? `${waiting === 1 ? "One waits" : `${waiting} wait`} for you to confirm what was recorded.` : "Nothing here needs you."} Press "Not what I said" if one is wrong.</p>
    ${answers.length ? `<ul class="answers">${answers.map(answerRow).join("")}</ul>` : "<p>None.</p>"}</div>`);
  cards.push(`<div><h3>Passkeys</h3>${(d.passkeys || []).length ? `<dl>${d.passkeys.map(k => `<dt>${esc(k.label)}<br><span class="note">${PASSKEY_KIND[k.kind] || PASSKEY_KIND.unknown}</span></dt><dd>${k.last_used_at ? `used ${hm(k.last_used_at)}` : "not used yet"}</dd>`).join("")}</dl>
    <a class="btn" href="enrol">Add another passkey</a>` : `<p>None registered. Run <code>yard owner enroll</code> on the yardd host, then open <a href="enrol">Register a passkey</a>.</p>`}</div>`);
  cards.push(`<div><h3>Your picture</h3><p class="picrow">${mark("owner")}<span>${ownPicture() ? "Shown beside your posts in place of your mark." : "None: your mark is shown."}</span></p>
    <button type="button" class="new" data-picture="sheet">Your picture</button></div>`);
  cards.push(pushCard(data.push));
  cards.push(`<div><h3>Controls</h3><p>${on ? "Pause stops new work from starting. Work in flight finishes." : pausedBy(l)}</p><div class="linkrow">${[["pause", "Pause yard"], ["resume", "Resume yard"], ["restart-role", "Restart a role"], ["restart-workers", "Restart yardd's workers"], ["stop-lane", "Stop a lane"]].map(([k, t]) =>
    `<button type="button" class="new${k === "stop-lane" || k === "restart-workers" ? " danger" : ""}" data-action="${k}" ${(k === "pause" && !on) || (k === "resume" && on) ? "disabled" : ""}>${t}</button>`).join("")}</div></div>`);
  const banner = on ? "" : `<div class="banner" role="status"><div><p><b>Yard is paused.</b> ${pausedBy(l)}</p><p class="q">New work waits. Work already running finishes.</p></div>
    <button type="button" class="new" data-action="resume">Resume yard</button></div>`;
  const heldLine = held > 0 ? `<p class="held">${held === 1 ? "1 ticket is" : `${held} tickets are`} waiting on someone and still holding a worker.</p>` : "";
  // A role with no daily budget that posts to it did not start (console-api.md ticket 21), and a thread the owner
  // started that triage left unplaced and untagged for an hour (ticket 16): one line each, at the top.
  const trouble = (d.trouble || []).map(t => t.kind === "untriaged"
    ? `<p class="held">${esc(nameOf(t.role))} has not placed <a href="#system/topic/${esc(t.topic)}">a thread you started at ${hm(t.since)}</a> or brought anyone in.</p>`
    : t.kind === "push"
    ? `<p class="held">Notifications to ${plural(t.count, "device", "devices")} have been failing since ${hm(t.since)}.</p>`
    : t.kind === "backup_push"
    ? `<p class="held">The nightly backup push has failed at ${plural(t.count, "destination", "destinations")} since ${hm(t.since)}.</p>`
    : t.kind === "backup_push_stale"
    ? `<p class="held">No nightly backup push has worked since ${hm(t.since)}.</p>`
    : `<p class="held">${esc(nameOf(t.role))} has no daily budget: ${plural(t.count, "post", "posts")} to it since ${hm(t.since)} started nothing.</p>`).join("");
  const lede = on ? "Everything is running. Trouble shows up as a thread under Needs you; this page is for when you want to look." : "Paused. Trouble still shows up as a thread under Needs you.";
  return `${banner}${heldLine}${trouble}<h2>System</h2><p class="lede">${lede}</p><div class="sysgrid">${cards.join("")}</div>`;
}
/* ---------- Settings (console-api.md, Amendment 13) ----------
   Five groups and a foot; each row opens a screen of its own at #settings/<row>. It reads GET /api/settings, and System for
   the passkeys, the backups, the recorded answers and the version. A row with nothing to show says so and still opens. */
const settingValue = (key, v) => v == null ? "none" : Array.isArray(v) ? (v.length ? v.join(", ") : "none")
  : typeof v === "number" && /_bytes$/.test(key) ? sizeText(v) : String(v);
/* The Files row's keys, by the last part of their name; the setting and kept reads, by a key's last part. */
const FILE_KEY = /^[a-z]+\.(file_max_bytes|files_max_total_bytes|file_kinds)$/;
const MODEL_KEY = /^models\.|^roles\.[^.]+\.model$/;
const SETTING_GROUPS = {
  models: ["Models", s => MODEL_KEY.test(s.key)],
  limits: ["Limits and timeouts", s => !MODEL_KEY.test(s.key) && !FILE_KEY.test(s.key)],
  files: ["Files", s => FILE_KEY.test(s.key)]
};
const settingOf = key => ((data.settings || {}).operating || []).find(s => s.key === key);
const ending = last => k => k.key.split(".").pop() === last;
const totalOf = () => ((data.settings || {}).operating || []).find(ending("files_max_total_bytes"));
const keptOf = last => (((data.settings || {}).kept || []).find(ending(last)) || {}).value;
const srow = (href, title, meta, cls = "") => `<a class="srow${cls}" href="#${esc(href)}"><span class="title">${esc(title)}</span>${meta ? `<span class="meta">${esc(meta)}</span>` : ""}</a>`;
const sgroup = (title, rows) => `<section class="sgroup"><h3>${esc(title)}</h3><div class="srows">${rows}</div></section>`;
function settingsHtml(d) {
  const row = state.row;
  if (row) return `<p><a class="back" href="#settings">← Settings</a></p>${settingsRowHtml(d, row)}`;
  const sys = data.system, keys = (sys && sys.passkeys) || [], roleList = data.roles ? data.roles.roles.filter(r => r.name !== OWNER) : null;
  const ops = d.operating || [], count = key => ops.filter(SETTING_GROUPS[key][1]).length;
  const answers = (sys && sys.recorded_answers) || [], backup = sys && sys.backup;
  const files = d.files || {}, total = totalOf();
  const devices = (keys.length ? keys.map(k => srow(`settings/passkey/${k.id}`, k.label, k.last_used_at ? `Used ${when(k.last_used_at)}` : "Not used yet")).join("") : srow("settings/passkeys", "Passkeys", sys ? "None registered" : "Not loaded"))
    + `<a class="srow" href="enrol"><span class="title">Add a device</span></a>`;
  const see = `<button type="button" class="srow" data-push="sheet"><span class="title">Notifications</span></button>`
    + srow("settings/hidden", "Hidden channels", hiddenWorks().length ? plural(hiddenWorks().length, "channel", "channels") : "None")
    + `<button type="button" class="srow" data-picture="sheet"><span class="title">Your picture</span><span class="meta">${ownPicture() ? "Set" : "None: your mark is shown"}</span></button>`;
  const runs = srow("settings/models", "Models", count("models") ? plural(count("models"), "setting", "settings") : "None")
    + srow("settings/limits", "Limits and timeouts", count("limits") ? plural(count("limits"), "setting", "settings") : "None")
    + srow("settings/files", "Files", files.used_bytes != null && total ? `${sizeText(files.used_bytes)} of ${sizeText(total.value)} used` : files.used_bytes != null ? `${sizeText(files.used_bytes)} used` : "")
    + srow("settings/roles", "Roles", roleList ? (roleList.length ? plural(roleList.length, "role", "roles") : "None") : "");
  const record = srow("settings/answers", "Answers recorded for you", answers.length ? plural(answers.length, "answer", "answers") : "None in 30 days")
    + srow("settings/backups", "Backups", backup && backup.last_at ? `Last ${when(backup.last_at)}` : "None yet");
  const stops = [["restart-role", "Restart a role"], ["stop-lane", "Stop a lane"], ["restart-workers", "Restart the workers"]]
    .map(([k, t]) => `<button type="button" class="srow${k === "restart-role" ? "" : " danger"}" data-action="${k}"><span class="title">${t}</span></button>`).join("");
  const foot = `<footer class="sfoot"><p>yardd ${sys && sys.version ? esc(sys.version) : "version not known"}</p><p>${esc(String(location.href).split("#")[0])}</p></footer>`;
  return `<h2>Settings</h2>${sgroup("This device and your others", devices)}${sgroup("What you see", see)}${sgroup("How Yard runs", runs)}${sgroup("The record", record)}${sgroup("Stopping things", stops)}${foot}`;
}
/* Hidden channels (Amendment 2026-12-06 (10)), by latest post: a row at the foot of Channels while any is hidden, and a
   row of Settings. A press opens the channel, whose header offers "Show in sidebar". */
const hiddenWorks = () => ((data.nav || {}).works || []).filter(w => w.hidden).sort((a, b) => (b.last_at || 0) - (a.last_at || 0));
const hiddenHtml = () => { const hs = hiddenWorks(); return `<h2>Hidden channels</h2>${hs.length ? `<div class="srows">${hs.map(w => srow(`w/${w.slug}`, w.name, w.last_at ? `Last post ${when(w.last_at)}` : w.kind === "stream" ? "Standing" : "")).join("")}</div>` : "<p>No hidden channels.</p>"}`; };
/* One operating setting: its value, the default, the bound, who set it and why; Change opens its sheet. */
function settingRowHtml(s) {
  const set = s.set_by != null;
  const who = set ? `Set by ${esc(nameOf(s.set_by))} ${when(s.at)}: ${esc(s.why)}` : "The default, from the config file.";
  return `<li class="setting"><p class="sk"><code>${esc(s.key)}</code></p>
    <p class="sv">${esc(settingValue(s.key, s.value))}${set ? ` <span class="note">default ${esc(settingValue(s.key, s.default))}</span>` : ""}</p>
    <p class="note">${who}${s.ignored ? ` Not in force: ${esc(s.ignored)}` : ""}</p>
    ${s.bound ? `<p class="note">Bound: ${esc(s.bound)}</p>` : ""}
    <div class="linkrow"><button type="button" class="new" data-setting="${esc(s.key)}">Change</button></div></li>`;
}
const keptHtml = (title, value) => `<li class="setting kept"><p class="sk">${esc(title)}</p><p class="sv">${esc(value)}</p><p class="note">Changed in the config file</p></li>`;
function settingsRowHtml(d, row) {
  const sys = data.system, ops = d.operating || [];
  const [kind, id] = row.split("/");
  if (kind === "passkey" || kind === "passkeys") {
    const keys = (sys && sys.passkeys) || [], k = keys.find(x => String(x.id) === id);
    if (!k) return `<h2>Passkeys</h2><p>${sys ? "No such passkey: it may have been removed." : "Could not load the passkeys."}</p><p><a href="enrol">Add a device</a></p>`;
    const only = keys.length === 1;
    return `<h2>${esc(k.label)}</h2><dl>${k.kind && k.kind !== "unknown" ? `<dt>Kind</dt><dd>${PASSKEY_KIND[k.kind] || ""}</dd>` : ""}<dt>Added</dt><dd>${when(k.created_at)}</dd><dt>Last used</dt><dd>${k.last_used_at ? when(k.last_used_at) : "Not used yet"}</dd></dl>
      <div class="field"><label for="pk-label">Name</label><textarea id="pk-label" rows="1" maxlength="64" data-was="${esc(k.label)}">${esc(k.label)}</textarea></div>
      <div class="linkrow"><button type="button" class="new" data-pk-rename="${esc(k.id)}">Rename</button><button type="button" class="new danger" data-pk-remove="${esc(k.id)}" ${only ? "disabled" : ""}>Remove</button></div>
      ${only ? `<p class="note">This is your only passkey. Add another before you remove it.</p>` : ""}`;
  }
  if (kind === "hidden") return hiddenHtml();
  if (SETTING_GROUPS[kind]) {
    const [title, pick] = SETTING_GROUPS[kind], rows = ops.filter(pick);
    let lead = "";
    if (kind === "files") {
      const total = totalOf(), used = (d.files || {}).used_bytes;
      lead = `<p class="lede">${used != null && total ? `${esc(sizeText(used))} of ${esc(sizeText(total.value))} used.` : used != null ? `${esc(sizeText(used))} used.` : ""}</p>`;
    }
    const kept = kind === "files" ? keptHtml("Script hosts a file may load from", settingValue("", keptOf("file_script_hosts"))) : "";
    return `<h2>${esc(title)}</h2>${lead}<p class="note">You may change any of these within its bound, with a reason. A value you set stays until you use the default again: a role cannot change it.</p>
      ${rows.length || kept ? `<ul class="settings-list">${rows.map(settingRowHtml).join("")}${kept}</ul>` : "<p>None.</p>"}`;
  }
  if (kind === "roles") {
    const rs = data.roles ? data.roles.roles.filter(r => r.name !== OWNER) : null;
    return `<h2>Roles</h2>${!rs ? "<p>Could not load the roles.</p>" : rs.length ? `<div class="srows">${rs.map(r => `<a class="srow" href="#settings/r/${esc(r.name)}"><span class="title">${esc(nameOf(r.name))}</span>${r.doing ? `<span class="meta">${esc(r.doing)}</span>` : ""}</a>`).join("")}</div>` : "<p>None.</p>"}`;
  }
  if (kind === "answers") {
    const answers = (sys && sys.recorded_answers) || [];
    return `<h2>Answers recorded for you</h2><p class="lede">What roles recorded in your name: each that still holds or waits for you, and the rest from the last 30 days. Press "Not what I said" if one is wrong.</p>
      ${answers.length ? `<ul class="answers">${answers.map(answerRow).join("")}</ul>` : "<p>None in 30 days.</p>"}`;
  }
  if (kind === "backups") {
    const b = (sys && sys.backup) || {}, where = keptOf("backup_dir");
    return `<h2>Backups</h2><dl><dt>The last one</dt><dd>${b.last_at ? when(b.last_at) : "None yet"}</dd><dt>The nightly one</dt><dd>${b.nightly_at ? `${when(b.nightly_at)}${b.nightly_ok === false ? ", failed" : ""}` : "None yet"}</dd>
      <dt>Where they go</dt><dd>${where ? `${where.host ? `${esc(where.host)}: ` : ""}${esc(where.directory)}` : "Not known"}</dd></dl><p class="note">Where they go is changed in the config file.</p>`;
  }
  return `<h2>Settings</h2><p>There is no such setting here.</p>`;
}
/* Change one operating setting: its value and why, sent as the owner's yard set; "Use the default" clears it. */
const setWhy = () => { const t = $("#set-why"); return t ? t.value.replace(/\s+/g, " ").trim() : ""; };
function settingValueOf(s, text) {
  const t = text.replace(/\s+/g, " ").trim(), was = s.value != null ? s.value : s.default;
  if (Array.isArray(was)) return t.split(",").map(x => x.trim()).filter(Boolean);
  if (typeof was === "number") return /^-?\d+$/.test(t) ? Number(t) : t;
  return t;
}
function settingSheet(key) {
  const s = settingOf(key);
  if (!s) return;
  const shown = Array.isArray(s.value) ? s.value.join(", ") : s.value == null ? "" : String(s.value);
  const check = () => {
    if (!$("#set-value").value.trim()) { $("#set-value").focus(); toast("Give a value"); return false; }
    if (setWhy()) return true;
    $("#set-why").focus(); toast("Say why you are changing it"); return false;
  };
  openSheet(`<h3 id="sheet-title">${esc(key)}</h3><p class="note">Now ${esc(settingValue(key, s.value))}; the default is ${esc(settingValue(key, s.default))}.${s.bound ? ` Bound: ${esc(s.bound)}.` : ""}</p>
    <div class="field"><label for="set-value">Value${Array.isArray(s.value) ? ' <span class="note">a list, separated by commas</span>' : ""}</label><textarea id="set-value" rows="1">${esc(shown)}</textarea></div>
    <div class="field"><label for="set-why">Why? <span class="note">Kept with the value, and shown to the roles.</span></label><textarea id="set-why" rows="2" maxlength="200"></textarea></div>
    ${s.set_by != null ? `<div class="linkrow"><button type="button" class="new" data-set-clear="${esc(key)}">Use the default</button></div>` : ""}`,
  () => send("settings", { key, value: settingValueOf(s, $("#set-value").value), why: setWhy() }, `${key} is set`), "Set", true, check);
}
const TONE = { normal: "", warn: "amber", bad: "red", good: "green" };
const tagFor = k => ({ decision: "green", alert: "red", report: "plain" }[k] || "plain");
function oldPostHtml(p) {
  const body = p.kind === "report" || p.kind === "decision" ? mdHtml(p.lines.join("\n")) : p.lines.map(b => `<div class="pos">${esc(b)}</div>`).join("");
  const d = p.decision;
  return body + (d ? `<div class="by">Decided by ${esc(p.sender)} ${hm(p.at)}; ${d.ratified_by ? `ratified by ${esc(d.ratified_by)} ${hm(d.ratified_at)}` : "not yet ratified"}</div>` : "");
}
const topicLink = t => `<a class="row" href="#${esc(state.view)}/topic/${esc(t.id)}"><span class="title">${esc(t.title)}</span> <span class="meta">${t.state === "closed" ? "done" : "open"}</span></a>`;
const topicList = (ts, none) => `<div class="list">${ts.length ? ts.map(topicLink).join("") : `<div class="row meta">${none}</div>`}</div>`;
/* "Reviewed by GPT-6.1 Terra (thorough): 3 findings, 2 fixed, 1 open. Round 2." */
function reviewSentence(r) {
  if (!r) return "Not reviewed yet.";
  const n = r.findings_open + r.findings_closed;
  const who = r.reviewers.length ? ` by ${r.reviewers.join(" and ")}` : "";
  const found = n ? `${n} finding${n === 1 ? "" : "s"}, ${r.findings_closed} fixed, ${r.findings_open} open` : "no findings";
  return `Reviewed${who} (${r.tier_words}): ${found}. Round ${r.round}.`;
}
/* Why by_cause is empty: no ticket needed a fix round, or each round that ran was sent no finding, so no cause. */
const noCauses = r => {
  const n = (r.per_ticket || []).filter(b => b.rounds !== "0").reduce((sum, b) => sum + b.tickets, 0);
  return n ? `${plural(n, "ticket", "tickets")} needed fix rounds in the last 7 days; none was sent a finding, so none has a cause.` : "No fix rounds in the last 7 days.";
};
const causeWords = c => String(c).replace(/_/g, " ");
/* Whole seconds as minutes under an hour, else hours to one place. */
const secsWords = s => s < 3600 ? `${Math.round(s / 60)} min` : `${(s / 3600).toFixed(1)} h`;
/* Where waiting went over the last 7 days (worker.md section 6b): each reason and host's time, largest first, then the
   time no run of yardd recorded. Parked, held and blocked tickets are not in it: the parks report beside it has them. */
function heldCard(r) {
  const since = r.held_from > Date.now() - 7 * 864e5 ? ` (since ${day(r.held_from)})` : "";
  const unseen = secsWords(Number(r.unseen_secs));
  const rows = r.held.map(h => `<tr><td>${esc(causeWords(h.reason))}${h.host ? ` on ${esc(h.host)}` : ""}</td><td>${Number(h.tickets)}</td><td>${secsWords(Number(h.total_secs))}</td><td>${secsWords(Number(h.median_secs))}</td><td>${secsWords(Number(h.p90_secs))}</td><td>${Number(h.peak_tickets)}</td><td>${secsWords(Number(h.lane_secs))}</td></tr>`).join("");
  const table = r.held.length
    ? `<table><thead><tr><th>Reason</th><th>Tickets</th><th>Total</th><th>Median</th><th>90th percentile</th><th>Most at once</th><th>Holding a lane</th></tr></thead><tbody>${rows}<tr><td>Not recorded</td><td></td><td>${unseen}</td><td></td><td></td><td></td><td></td></tr></tbody></table>`
    : `<p>No ticket waited in this window. Not recorded: ${unseen}.</p>`;
  return `<div><h3>Where waiting went, last 7 days${since}</h3>${table}<p class="note">Parked, held and blocked tickets are in <a href="#parks" data-jump="parks">the parks report</a>.</p></div>`;
}
/* Blocked time by the ticket that blocks, over the last 7 days (parks.md section 5a): ten rows, then "Show all <n>" opens
   the rest in place from the rows already read, and "Show fewer" puts it back (D-343-1). */
const BLOCKED_ROWS = 10;
function blockedCard(r) {
  const since = r.blocked_from > Date.now() - 7 * 864e5 ? ` (since ${day(r.blocked_from)})` : "";
  const all = state.blockedAll, rows = all ? r.blocked : r.blocked.slice(0, BLOCKED_ROWS);
  const body = rows.map(b => `<tr><td><a href="#system/t/${esc(b.ticket)}">${esc(b.ticket)}</a> ${esc(b.title)}</td><td>${esc(b.state)}</td><td>${Number(b.tickets)}</td><td>${secsWords(Number(b.total_secs))}</td><td>${secsWords(Number(b.sole_secs))}</td></tr>`).join("");
  const table = r.blocked.length
    ? `<table id="blocked-rows"><thead><tr><th>Blocking ticket</th><th>State</th><th>Tickets</th><th>Total</th><th>Only blocker (upper bound)</th></tr></thead><tbody>${body}</tbody></table>`
    : "<p>None.</p>";
  const more = r.blocked.length > BLOCKED_ROWS
    ? `<button type="button" data-blocked-all aria-controls="blocked-rows" aria-expanded="${all}">${all ? "Show fewer" : `Show all ${r.blocked.length}`}</button>`
    : "";
  return `<div><h3>Blocked on a ticket, last 7 days${since}</h3>${table}${more}</div>`;
}
/* Unassisted merges, parks by reason and wait conditions over the last 7 days (parks.md section 5). */
function parksCard(r) {
  const u = r.unassisted;
  const since = r.waits_from > Date.now() - 7 * 864e5 ? ` (since ${day(r.waits_from)})` : "";
  const parks = r.parks.length ? `<table><thead><tr><th>Reason</th><th>Parks</th><th>Median</th><th>90th percentile</th><th>Repeated</th></tr></thead><tbody>${r.parks.map(p => `<tr><td>${esc(causeWords(p.reason))}</td><td>${Number(p.count)}</td><td>${secsWords(Number(p.median_secs))}</td><td>${secsWords(Number(p.p90_secs))}</td><td>${Number(p.repeat_share)}%</td></tr>`).join("")}</tbody></table>` : "<p>None.</p>";
  const waits = r.waits.length ? `<table><thead><tr><th>Condition</th><th>Opened</th><th>Time open</th><th>Most tickets</th></tr></thead><tbody>${r.waits.map(w => `<tr><td>${esc(w.condition)}</td><td>${Number(w.opened)}</td><td>${secsWords(Number(w.open_secs))}</td><td>${Number(w.peak_tickets)}</td></tr>`).join("")}</tbody></table>` : "<p>None.</p>";
  return `<div id="parks"><h3>Merged with no help, last 7 days: ${Number(u.count)} of ${Number(u.total)}</h3><p class="note">No park and no hand between claim and merge.</p><h3>Parks, last 7 days</h3>${parks}<h3>Wait conditions, last 7 days${since}</h3>${waits}</div>`;
}
/* Each finding's first line, then its cause, the round it was found in and the round it closed in. */
function findingRow(f) {
  const found = f.raised === 0 ? "found in the first review" : `found in round ${f.raised}`;
  const end = f.state === "open" ? "open" : f.closed != null ? `closed in round ${f.closed}` : "closed";
  return `<li>${esc(f.text)} <span class="meta">${esc(causeWords(f.cause))} · ${found} · ${end}</span></li>`;
}
const day = ms => new Date(ms).toLocaleDateString([], { day: "numeric", month: "short" });
function decisionRow(d) {
  const by = d.kind === OWNER_KIND ? "You" : d.decided_by || d.kind;
  const line = [by, d.ratified_by ? `ratified by ${d.ratified_by}` : d.kind === "team" ? "not yet ratified" : "", day(d.at)].filter(Boolean).join(", ");
  return `<div class="row decision${d.replaced_by ? " replaced" : ""}">${mdHtml(d.text, null, "dtext")}
    <div class="meta">${esc(line)}${d.replaced_by ? ` · replaced by ${esc(d.replaced_by)}` : ""}</div><div class="id small">${esc(d.id)}</div></div>`;
}
/* A ticket's cost and tokens by kind: sums of what its jobs recorded, each marked partial with the jobs behind it. */
function spendCard(s) {
  const of = n => n === s.jobs ? "" : ` (${n} of ${s.jobs} jobs)`;
  const kinds = { input: "Input", output: "Output", cache_read: "Cache read", cache_write: "Cache write" };
  const est = s.estimated_usd > 0 ? `, $${s.estimated_usd.toFixed(2)} estimated` : "";
  return `<div class="card" data-part="spend"><h3>Spend</h3><dl class="kv"><dt>Cost</dt><dd>$${s.cost_usd.toFixed(2)}${of(s.cost_jobs)}${est}</dd>
    ${s.tokens.map(k => `<dt>${esc(kinds[k.kind] || k.kind)} tokens</dt><dd>${Number(k.total).toLocaleString("en")}${of(k.jobs)}</dd>`).join("")}</dl></div>`;
}
/* Why a ticket is urgent, first that applies (D-138-1): its own level, then its mark as main's fix, then the ticket it
   inherits from (console-api.md, GET /api/tickets). Null when its effective priority is not urgent. */
function urgentWhy(t) {
  if (t.priority_effective !== "urgent") return null;
  const said = (by, why) => [by ? ` by ${by}` : "", why ? `: ${why}` : ""].join("");
  if (t.priority === "urgent") return `Urgent, set${said(t.priority_by, t.priority_why)}`;
  if (t.fixes_main && !t.priority_from) return `Urgent: marked as the fix for main${said(t.fixes_main_by, t.fixes_main_why)}`;
  if (t.priority_from) return `Urgent: it blocks ${t.priority_from}, which is urgent`;
  return "Urgent";
}
/* A Tickets row's chips (Amendment 23, "Chips"): "urgent" first, then labels. No "low" or "fixes main" chip.
   The console has no Tickets place yet: t-452 builds it, is blocked by t-138, and its rows call this. */
function ticketChips(t) {
  const why = urgentWhy(t);
  const urgent = why ? `<span class="tag urgent" role="img" title="${esc(why)}" aria-label="${esc(why)}">urgent</span>` : "";
  return [urgent, ...(t.labels || []).map(l => `<span class="tag">${esc(l)}</span>`)].filter(Boolean).join(" ");
}
/* The ticket page, in the order the owner reads it: what it is and where it is, what it is for, what done means,
   how review went, what its jobs spent, what was decided, the threads, then the steps (closed unless parked), then the links. */
function ticketView(t, [openTs, closedTs]) {
  let h = `<div class="l1"><span class="id">${esc(t.id)}</span> <span class="tag plain">${esc(t.repo)}</span>${(t.labels || []).map(l => ` <span class="tag">${esc(l)}</span>`).join("")}${t.host ? ` <span class="meta">on the ${esc(t.host)}</span>` : ""}</div>
    <div class="qtitle">${esc(t.title)}</div><div class="pos ${TONE[t.tone] || ""}">${esc(t.position)}</div>`;
  if (t.group === "ready") h += `<div class="card"><h3>Position</h3><p>On the ready list. Nothing blocks it.${t.note ? " " + esc(t.note) : ""}</p></div>`;
  if (t.park) h += `<div class="card"><h3>Parked</h3><dl class="kv"><dt>Reason</dt><dd>${esc(t.park.reason)}</dd><dt>Seen</dt><dd>${esc(t.park.seen)}</dd><dt>Who has it</dt><dd>${esc(t.park.who || "not known")}</dd></dl>
      ${t.question != null ? `<button class="btn primary" type="button" data-open="topic" data-id="${esc(t.question)}">Answer the question</button>` : ""}</div>`;
  if (t.problem != null) h += `<div class="card" data-part="problem"><h3>Problem</h3>${mdHtml(t.problem)}</div>`;
  if (t.after != null) h += `<div class="card" data-part="after"><h3>After this</h3>${mdHtml(t.after)}</div>`;
  if (t.problem == null && t.after == null) h += `<div class="card" data-part="intro"><h3>What it is for</h3>${t.intro ? mdHtml(t.intro) : `<p class="meta">This ticket does not say what it is for.</p>`}</div>`;
  if (t.done_when.length) h += `<div class="card" data-part="done-when"><h3>Done when</h3><ul>${t.done_when.map(x => `<li>${mdHtml(x)}</li>`).join("")}</ul></div>`;
  const findings = t.findings || [];
  h += `<div class="card" data-part="review"><h3>Review</h3><p>${esc(reviewSentence(t.review))}${typeof t.rounds === "number" ? ` ${esc(plural(t.rounds, "fix round", "fix rounds"))} so far.` : ""}</p>${findings.length ? `<ul class="findings">${findings.map(findingRow).join("")}</ul>` : ""}</div>`;
  if (t.spend && t.spend.jobs) h += spendCard(t.spend);
  const live = t.decisions.filter(d => !d.replaced_by), replaced = t.decisions.filter(d => d.replaced_by);
  h += `<div class="card" data-part="decisions"><h3>Decisions</h3>${live.length ? `<div class="list">${live.map(decisionRow).join("")}</div>` : `<p class="meta">None recorded.</p>`}
    ${replaced.length ? `<details class="replaced"><summary>Show replaced (${replaced.length})</summary><div class="list">${replaced.map(decisionRow).join("")}</div></details>` : ""}</div>`;
  h += runsCard(sess[runsSource(t.id)]);
  if (openTs && closedTs && (openTs.topics.length || closedTs.topics.length || older.length)) h += `<h3 class="sec" data-part="topics">Threads</h3>${topicList(openTs.topics.concat(closedTs.topics, older), "None.")}${olderButton(closedTs.next_before)}`;
  if (t.steps.length) h += `<details class="card" data-part="steps"${t.park ? " open" : ""}><summary>Steps</summary><ol class="tl">${t.steps.map(s => `<li class="${s.state === "done" ? "" : esc(s.state)}"><span class="t">${hm(s.at)}</span><span class="dot" aria-hidden="true"></span><span class="what">${esc(s.text)}${s.state === "now" ? ' <span class="sr">(current)</span>' : ""}</span></li>`).join("")}</ol></details>`;
  const links = [];
  if (httpsOnly(t.pr_url)) links.push(`<a href="${esc(t.pr_url)}" target="_blank" rel="noopener noreferrer" data-ext="PR #${esc(t.pr)}">PR #${esc(t.pr)}</a>`);
  /* The pull request's files view (console-cards.md, Changes on a ticket's page); a diff drawn here waits for the app. */
  if (httpsOnly(t.pr_url)) links.push(`<a href="${esc(t.pr_url.replace(/\/+$/, ""))}/files" target="_blank" rel="noopener noreferrer" data-ext="the changes in PR #${esc(t.pr)}">Changes</a>`);
  if (httpsOnly(t.issue_url)) links.push(`<a href="${esc(t.issue_url)}" target="_blank" rel="noopener noreferrer" data-ext="issue #${esc(t.issue)}">Issue #${esc(t.issue)}</a>`);
  if (links.length) h += `<div class="card"><h3>Links</h3><div class="linkrow">${links.join("")}</div></div>`;
  if (t.group === "flight" || t.group === "parked") h += `<button type="button" class="btn danger" data-action="stop-lane" data-lane="${esc(t.id)}">Stop this lane</button>`;
  return h;
}
/* ---------- sessions (harness.md section 3; console-api.md, Amendment 26) ----------
   A ticket's runs on its page, one run on a page of its own, and search over every run's events. These reads want the
   owner signed in, so they are read apart from the others: a 401 offers Sign in where the content would be, and never
   reads as yardd being down. Every event's text is drawn as plain text: it is what a session was given or wrote. */
const sess = {};   // a ticket's runs, by read name: { status, data } or { status, error }
const runs = {};   // run id -> { run, events, drawn: how many events are on screen, status, error }
let runJump = null;   // { run, n }: the event a search hit opened, until it is drawn
const search = { q: "", turn: 0, timer: null, answer: null, from: "inbox" };
const runsSource = id => `tickets/${encodeURIComponent(id)}/sessions`;
async function sessRead(name) {
  try {
    const r = await getJSON(source(name));
    const j = await r.text().then(JSON.parse).catch(() => null);
    if (!r.ok || !j) return { status: r.status, error: (j && (j.detail || j.error)) || `HTTP ${r.status}` };
    return { status: r.status, data: j };
  } catch (e) { return { status: 0, error: e.message }; }
}
const sessFailed = s => s.status === 401
  ? `<p class="meta">Sessions are read signed in.</p><button type="button" class="btn" data-sess-signin>Sign in</button>`
  : `<p class="empty">Could not load: ${esc(s.error)}</p>`;
/* The session reads behind what is on screen: the open ticket's runs, or the open run's new events. True when either changed. */
async function syncSessions() {
  const o = state.open;
  if (o && o.kind === "t") {
    const name = runsSource(o.id), was = JSON.stringify(sess[name]);
    sess[name] = await sessRead(name);
    return JSON.stringify(sess[name]) !== was;
  }
  return o && o.kind === "s" ? syncRun(String(o.id)) : false;
}
/* A run's events after the last held. A run that has ended has nothing more to read. */
async function syncRun(id) {
  const have = runs[id];
  if (have && have.run && have.run.ended_at != null) return false;
  const after = have && have.events.length ? have.events[have.events.length - 1].n : null;
  const s = await sessRead(`sessions/${encodeURIComponent(id)}/events${after != null ? `?after=${after}` : ""}`);
  if (s.error) {
    const changed = !have || have.error !== s.error;
    runs[id] = { ...(have || { run: null, events: [], drawn: 0 }), status: s.status, error: s.error };
    return changed;
  }
  const fresh = s.data.events.filter(e => after == null || e.n > after);
  const changed = !have || !have.run || !!have.error || fresh.length > 0 || have.run.ended_at !== s.data.run.ended_at;
  runs[id] = { run: s.data.run, events: (have ? have.events : []).concat(fresh), drawn: have ? have.drawn : 0, status: s.status, error: null };
  return changed;
}
const KIND_WORD = { told: "Told", said: "Said", tool: "Tool", compacted: "Context compacted", usage: "Usage", end: "Ended" };
const runWhen = r => `started ${when(r.started_at)}${r.ended_at == null ? ", running" : `, ended ${when(r.ended_at)}`}`;
function runsCard(s) {
  let h = `<div class="card" data-part="sessions"><h3>Sessions</h3>`;
  if (!s) return h + `<p class="meta">Loading…</p></div>`;
  if (s.error) return h + sessFailed(s) + `</div>`;
  if (!s.data.runs.length) return h + `<p class="meta">No sessions yet.</p></div>`;
  return h + `<div class="list">${s.data.runs.map(r => `<button type="button" class="t run" data-open="s" data-id="${esc(r.id)}"><span class="title">${esc(cap(r.kind))}${r.side === "review" && r.kind !== "review" ? " (review)" : ""}${r.model ? ` · ${esc(r.model)}` : ""}</span><span class="meta">${esc(runWhen(r))} · ${esc(plural(r.events, "event", "events"))}</span></button>`).join("")}</div></div>`;
}
/* The run's one line: its ticket or role, kind, model and harness, when, and what was removed. */
function runHead(r) {
  const who = r.ticket ? `<a href="#${esc(state.view)}/t/${esc(r.ticket)}" data-ticket="${esc(r.ticket)}">${esc(r.ticket)}</a>` : esc(nameOf(r.role || ""));
  const ran = [r.model, r.harness].filter(Boolean).map(esc).join(" in ");
  return `<p class="meta" id="run-head">${who} · ${esc(r.kind)}${r.side === "review" && r.kind !== "review" ? " (review)" : ""}${ran ? ` · ${ran}` : ""} · ${esc(runWhen(r))}${r.removed ? ` · ${esc(plural(r.removed, "secret", "secrets"))} removed` : ""}</p>`;
}
const num = v => v == null ? "?" : Number(v).toLocaleString();
function eventHtml(e) {
  const m = e.meta || {}, at = `<time>${esc(hm(e.at))}</time>`, gone = m.removed ? ` <span class="meta">${esc(plural(m.removed, "secret", "secrets"))} removed</span>` : "";
  const plain = text => text ? `<pre class="evt">${esc(text)}</pre>` : "";
  let head = `<b>${KIND_WORD[e.kind] || esc(e.kind)}</b>`, body = "";
  if (e.kind === "told" || e.kind === "said") body = plain(e.text);
  else if (e.kind === "tool") {
    head = `<b>${esc(m.name || "Tool")}</b>${m.failed ? ' <span class="tag">failed</span>' : ""}`;
    body = `${e.text ? `<pre class="evt code">${esc(e.text)}</pre>` : ""}${m.result ? `<pre class="evt result">${esc(m.result)}</pre>` : ""}${m.left_out ? `<p class="meta">${esc(plural(m.left_out, "byte", "bytes"))} left out</p>` : ""}`;
  } else if (e.kind === "compacted") body = m.before != null || m.after != null ? `<p class="meta">${num(m.before)} → ${num(m.after)} tokens</p>` : "";
  else if (e.kind === "usage") body = `<p class="meta">In ${num(m.input)}, out ${num(m.output)}, cache read ${num(m.cache_read)}, cache write ${num(m.cache_write)}</p>`;
  else if (e.kind === "end") body = `<p class="meta">${[m.status ? esc(m.status) : "", m.ended && m.ended !== "finished" ? esc(m.ended) : "", m.limit ? "stopped by a limit" : "", m.retries ? esc(plural(m.retries, "retry", "retries")) : ""].filter(Boolean).join(" · ")}</p>${plain(e.text)}`;
  else body = plain(e.text);
  return `<div class="ev ${esc(e.kind)}" id="ev-${esc(e.n)}" data-n="${esc(e.n)}"><p class="evh">${head} ${at}${gone}</p>${body}</div>`;
}
function runBody(r) {
  if (!r) return `<p class="empty">Loading…</p>`;
  if (!r.run) return sessFailed(r);
  /* An error after the run loaded (a 401 once the owner's session ends) shows above the events, which stay: the notice is
     its own element so a poll can set or clear it without drawing the events again. */
  const events = r.run.pruned_at != null && !r.events.length
    ? `<p class="empty">Its events were deleted ${esc(when(r.run.pruned_at))}, by age. The run's row stays.</p>`
    : r.events.length ? r.events.map(eventHtml).join("") : `<p class="empty">No events yet.</p>`;
  return `${runHead(r.run)}<div id="run-notice">${r.error ? sessFailed(r) : ""}</div><div class="events" id="run-events" data-run="${esc(r.run.id)}">${events}</div>`;
}
/* Whether the end of the events is in view: then an append keeps it in view; else the reader's place does not move. */
function atEnd(box) { return box.scrollHeight - box.scrollTop - box.clientHeight < 4; }
function renderRun(full) {
  const col = $("#thread"), id = String(state.open.id), r = runs[id], list = col.querySelector("#run-events");
  col.dataset.topic = ""; col.dataset.state = "";
  if (!full && r && r.run && list && list.dataset.run === id) {   // a poll: the line and notice are redrawn and new events appended
    const before = canMeasure() ? scrollBox(list) : null, end = before ? atEnd(before) : false;
    col.querySelector("#run-head").outerHTML = runHead(r.run);
    col.querySelector("#run-notice").innerHTML = r.error ? sessFailed(r) : "";
    if (r.events.length > r.drawn) {
      if (!r.drawn) list.innerHTML = "";   // the "No events yet." line, or the note that they were deleted
      list.insertAdjacentHTML("beforeend", r.events.slice(r.drawn).map(eventHtml).join(""));
      r.drawn = r.events.length;
    }
    /* The box is chosen again after the append: a run that just grew past the window scrolls in its column, not the page. */
    if (end && canMeasure()) { const box = scrollBox(list); box.scrollTop = box.scrollHeight; }
    jumpRun();
    return;
  }
  col.innerHTML = `<header><div><h2>${BACK}Session ${esc(id)}</h2></div></header><div class="screen">${runBody(r)}</div>`;
  if (r && r.run) r.drawn = r.events.length;
  jumpRun();
}
/* A search hit opens the run at its event, scrolled to it and marked, once the event is drawn. */
function jumpRun() {
  const j = runJump;
  if (!j || !state.open || state.open.kind !== "s" || String(state.open.id) !== j.run) return;
  const e = document.querySelector(`#thread #ev-${j.n}`);
  if (!e || !e.classList) return;
  runJump = null;
  e.classList.add("hit");
  if (e.scrollIntoView) e.scrollIntoView({ block: "center" });
}
/* Search: Sessions as a kind (Amendment 11; Amendment 26). Until ticket 42 adds threads and tickets, it is the only kind,
   so the place and sender chips are not drawn. */
function openSearch() {
  if (state.view === "search" && !state.open) { const b = $("#sq"); if (b) b.focus(); return; }
  navigate("search", null);
}
function searchInput(q) {
  search.q = q;
  search.turn++;   // an answer to the query before this key is not drawn, while the next waits out its 200 ms
  clearTimeout(search.timer);
  search.timer = setTimeout(runSearch, 200);   // asked 200 ms after the last key
}
async function runSearch() {
  const q = search.q.trim(), turn = ++search.turn;
  if (new TextEncoder().encode(q).length < 2) { search.answer = null; drawResults(); return; }
  const s = await sessRead(`sessions/search?q=${encodeURIComponent(q)}`);
  if (turn !== search.turn) return;   // an answer to an older query is dropped
  search.answer = { q, ...s };
  drawResults();
}
/* The snippet, escaped, with each found word bold: the store marks a found word with [ and ]; a bracket that holds no word
   of the query is the text's own and stays. */
function snippetHtml(text, q) {
  const words = String(q).toLowerCase().split(/[\s\p{P}]+/u).filter(Boolean);
  return esc(text).replace(/\[([^[\]]*)\]/g, (all, w) => words.some(x => w.toLowerCase().startsWith(x)) ? `<b>${w}</b>` : all);
}
function hitRow(h, q) {
  const who = h.ticket ? `${esc(h.ticket)}${h.title ? ` ${esc(h.title)}` : ""}` : esc(nameOf(h.role || ""));
  const cur = state.open && state.open.kind === "s" && String(state.open.id) === String(h.run) && state.open.event === h.n;
  return `<button type="button" class="t hit" data-open="s" data-id="${esc(h.run)}" data-event="${esc(h.n)}"${cur ? ' aria-current="true"' : ""}><span class="title">${who}</span><span class="meta">${esc(KIND_WORD[h.kind] || h.kind)} · ${esc(when(h.at))}</span><span class="snip">${snippetHtml(h.snippet, q)}</span></button>`;
}
function resultsHtml() {
  const a = search.answer;
  if (!a) return "";
  if (a.error) return sessFailed(a);
  return a.data.hits.length ? a.data.hits.map(h => hitRow(h, a.q)).join("") : `<p class="empty">No sessions match.</p>`;
}
function drawResults() {
  const r = document.querySelector("#list #sres");
  if (r && state.view === "search") r.innerHTML = resultsHtml();
}
/* The box is drawn once: a poll redraws only the results, so typing is never interrupted. */
function renderSearch(list, first) {
  if (!first && list.querySelector("#sq") && list.querySelector("#sres")) { drawResults(); return; }
  list.innerHTML = `<header><h2 id="list-title">Search</h2></header>
    <div class="field"><label class="sr" for="sq">Search</label><input type="search" id="sq" autocomplete="off" placeholder="Search" value="${esc(search.q)}"></div>
    <div class="kchips" role="group" aria-label="Kind"><button type="button" class="kchip" aria-pressed="true" disabled>Sessions</button></div>
    <div class="results" id="sres">${resultsHtml()}</div>`;
}
/* A role's usage per day (roles.md section 6): its activations beside the long session's recorded day. */
const count = n => n == null ? "–" : Number(n).toLocaleString("en");
const usage = u => `in ${count(u.tokens_in)} · cache read ${count(u.cache_read)} · cache write ${count(u.cache_write)} · out ${count(u.tokens_out)} · wall ${u.wall_ms == null ? "–" : `${Math.round(u.wall_ms / 60000)} min`}`;
function usageDays(a) {
  if (!a) return failed(openSources()[2]);
  return `<div class="list">${a.days.map(d => `<div class="row"><div class="l1"><span class="id">${esc(d.day)}</span><span class="meta">${d.activations} activation${d.activations === 1 ? "" : "s"} · misses ${d.misses_by_role} by itself, ${d.misses_by_others} by others</span></div>
    ${d.activations ? `<div class="meta">Activations: ${usage(d)}</div>` : ""}<div class="meta">Long session: ${d.session ? `${usage(d.session)} · ${count(d.session.turns)} turns` : "not recorded"}</div></div>`).join("")}</div>`;
}
function roleView(r, topics, activations) {
  return `<div class="card"><div class="doing">${esc(r.doing || "no status set")}</div><div class="meta">${r.since ? `since ${hm(r.since)}` : ""}</div></div>
    <h3 class="sec">Waiting on</h3><div class="list">${r.waiting.length ? r.waiting.map(w => `<div class="row">${esc(w)}</div>`).join("") : `<div class="row meta">Nothing.</div>`}</div>
    <h3 class="sec">Open threads with you</h3>${topics ? topicList(topics.topics, "None open.") : failed(openSources()[1])}
    <h3 class="sec">Commitments</h3><div class="list">${(r.commitments || []).length ? r.commitments.map(c => `<div class="row"><div class="l1"><span class="id">${esc(c.id)}</span><span class="tag ${c.state === "fired" ? "amber" : ""}">${esc(c.state)}</span><span class="meta">${esc(c.trigger)}${c.repeat ? ` · repeats · fired ${esc(c.fires)} ${c.fires === 1 ? "time" : "times"} · ${esc(c.tokens)} tokens` : ""}</span></div><div>${esc(c.text)}</div></div>`).join("") : `<div class="row meta">None.</div>`}</div>
    <h3 class="sec">Repo rules not yet in a document</h3><div class="list">${(r.repo_decisions || []).length ? r.repo_decisions.map(d => `<div class="row"><div class="l1"><span class="id">${esc(d.id)}</span><span class="tag ${d.state === "lapsed" ? "red" : "amber"}">${esc(d.state)}</span><span class="meta">${esc(d.repo)} · ${esc(d.doc)} · ${esc(d.doc_ticket)}</span></div>${mdHtml(d.text)}</div>`).join("") : `<div class="row meta">None.</div>`}</div>
    <h3 class="sec">Posted today</h3><div class="list">${r.posts.length ? r.posts.map(p => `<div class="row"><span class="meta">${hm(p.at)}</span> <span class="tag ${tagFor(p.kind)}">${esc(p.kind)}</span>${oldPostHtml(p)}</div>`).join("") : `<div class="row meta">Nothing yet.</div>`}</div>
    <h3 class="sec">Usage, last 7 days</h3>${usageDays(activations)}`;
}
/* Closed pages after the first on a ticket page, fetched by "Show older"; polling refreshes only the first. */
const older = [];
older.start = undefined;   // the cursor the first older page was fetched with
const olderButton = first => { const next = older.next === undefined ? first : older.next; return next != null ? `<button type="button" class="btn" data-older="${esc(next)}">Show older</button>` : ""; };
const closedQuery = () => `topics?state=closed&ticket=${encodeURIComponent(state.open.id)}`;
async function closedPage(before) {
  const name = `${closedQuery()}&before=${encodeURIComponent(before)}`;
  const r = await getJSON(source(name));
  if (!r.ok) throw new Error(`HTTP ${r.status}`);
  const text = await r.text();
  return JSON.parse(FIXTURES ? fixtureTopics(name, text) : text);
}
const olderMark = () => `${older.length}|${older.start}|${older.next}`;   // changes when loadOlder or syncOlder changes the list
async function loadOlder(before) {
  const o = state.open, was = olderMark();
  try {
    const j = await closedPage(before);
    if (state.open !== o || olderMark() !== was) return false;   // the owner moved on, or a sync rebuilt the list, while it loaded
    if (!older.length) older.start = before;
    older.push(...j.topics); older.next = j.next_before;
    return true;
  } catch (e) { toast(`Could not load older topics: ${e.message}`); return false; }
}
/* When a topic closes, the first page's last topic drops off it and the older pages start below that topic.
   Fetch the pages again from the first page's new cursor, down to the oldest topic held. True when the list changed. */
async function syncOlder() {
  const o = state.open, first = o && o.kind === "t" ? data[closedQuery()] : null;
  if (!first || !older.length || String(first.next_before) === String(older.start)) return false;
  const was = olderMark();
  try {
    const held = older.next, got = [];
    let before = first.next_before, next = before;
    while (before != null) {
      const j = await closedPage(before);
      if (state.open !== o || olderMark() !== was) return false;
      got.push(...j.topics); next = before = j.next_before;
      if (held != null && before != null && Number(before) <= Number(held)) break;
    }
    const onFirst = new Set(first.topics.map(t => t.id));
    older.length = 0; older.push(...got.filter(t => !onFirst.has(t.id)));
    older.next = next; older.start = first.next_before;
    return true;
  } catch (e) { errors[closedQuery()] = e.message; return false; }
}

/* ---------- sheets ---------- */
/* The sheet is shown before yardd says whether this press needs the passkey ([console] signed_writes), and the page keeps
   no copy of that setting, so the note promises only what holds under both. */
const PASSKEY = `<div class="pk">Keep list</div><p class="note">yardd acts once, and only for your signed-in session. If it asks for your passkey, your device does when you confirm. The press is recorded on the board with the time, your name as owner and the passkey's name.</p>`;
function openSheet(html, onConfirm, confirmLabel, plain, check) {
  const s = $("#sheet");
  $("#sheet-body").innerHTML = html + (plain ? "" : PASSKEY) + `
    <div class="acts"><button type="button" class="new" data-sheet="cancel">Cancel</button><button type="button" class="send" data-sheet="ok">${esc(confirmLabel)}</button></div>`;
  s._ok = onConfirm; s._check = check || null;
  if (!s.open) s.showModal();   // a sheet opened from another sheet (More, then Move) takes its place
}
/* A sheet of actions, each one press: More on a thread's header and a long press on a row. */
function actionSheet(title, buttons, lead = "", cls = "") {
  const s = $("#sheet");
  $("#sheet-body").innerHTML = `${lead}<h3 id="sheet-title">${esc(title)}</h3><div class="acts list-acts${cls}">${buttons}<button type="button" class="new" data-sheet="cancel">Cancel</button></div>`;
  s._ok = null; s._check = null;
  if (!s.open) s.showModal();
}
/* Your picture: a file or the camera roll, sent as its bytes; Remove clears it. yardd reads the type from the bytes. */
function pictureSheet() {
  picTurn++;   // a fit from an earlier sheet is dropped
  const has = ownPicture();
  actionSheet("Your picture", `<p class="q">A PNG, JPEG or WebP, at most 512 KB and 64 to 1024 pixels a side. Large photos are made smaller to fit. It is shown in a circle wherever your mark is.</p>
    <p class="picrow">${mark("owner")}<span>${has ? "Your picture now." : "No picture: your mark is shown."}</span></p>
    <div class="field"><label for="pic-file">Picture</label><input type="file" id="pic-file" accept="image/png,image/jpeg,image/webp,image/heic,image/heif"></div>
    <button type="button" class="send" data-picture="set">Use this picture</button>${has ? `<button type="button" class="new danger" data-picture="clear">Remove your picture</button>` : ""}`);
}
/* Each picture write takes a turn. A fit still running when the sheet is opened again, cancelled or closed, the file
   changed, or another write started is dropped and sends nothing; and one write is sent at a time, so a later choice
   is never overwritten by an earlier one. */
let picTurn = 0, picSending = false;
async function pictureWrite(how) {
  if (picSending) { toast("Your picture is still being sent"); return; }
  const turn = ++picTurn;
  let body = null, f = null;
  if (how === "set") {
    const i = $("#pic-file");
    f = i && i.files && i.files[0];
    if (!f) { toast("Pick a picture first"); return; }
    const fit = await fitPicture(f);
    const still = turn === picTurn && $("#sheet").open && (($("#pic-file") || {}).files || [])[0] === f;
    if (!still) return;   // the owner moved on while it was being fitted
    if (!fit.ok) { toast(fit.why); return; }
    body = fit.blob;
  }
  picSending = true;
  try {
    const done = await sendBytes(how === "set" ? "POST" : "DELETE", "picture", body, how === "set" ? "Your picture is set" : "Your picture is cleared");
    if (done && turn === picTurn && $("#sheet").open) $("#sheet").close();
  } finally { picSending = false; }
}
/* Fitting a picture to yardd's limits before it is sent (t-367), with the browser's own decoder and canvas. yardd still
   checks every picture: this only saves the owner a refusal. A picture already within every limit goes byte for byte;
   one too big is scaled to PIC.side on its longest side, the right way up, and encoded as WebP (JPEG where the browser
   cannot encode WebP), the quality stepping down until it fits. The type is read from the leading bytes, as yardd
   reads it, not from the browser's label. */
const PIC = { side: 1024, min: 64, bytes: 512 * 1024, qualities: [0.85, 0.75, 0.65, 0.55, 0.5] };
const PIC_LIMITS = "A picture must be 64 to 1024 pixels a side";
const PIC_UNREADABLE = "This picture's format can't be read here; try a JPEG or PNG.";
const PIC_UNMADE = "Not sent: this browser couldn't make the picture smaller; try a JPEG or PNG under 512 KB and 1024 pixels a side.";
async function pictureType(f) {
  let b;
  try { b = new Uint8Array(await f.slice(0, 12).arrayBuffer()); } catch (e) { return null; }
  const at = (i, bytes) => bytes.every((x, k) => b[i + k] === x), ascii = t => [...t].map(c => c.charCodeAt(0));
  if (at(0, [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a])) return "image/png";
  if (at(0, [0xff, 0xd8, 0xff])) return "image/jpeg";
  if (at(0, ascii("RIFF")) && at(8, ascii("WEBP"))) return "image/webp";
  return null;
}
/* The canvas's encoding, or null when it fails (toBlob gives null, or throws). */
const canvasBlob = (canvas, type, q) => new Promise(res => { try { canvas.toBlob(res, type, q); } catch (e) { res(null); } });
async function fitPicture(f) {
  if (typeof createImageBitmap !== "function") return { ok: true, blob: f };   // no decoder here: yardd decides
  let bmp;
  try { bmp = await createImageBitmap(f, { imageOrientation: "from-image" }); }
  catch (e) { return { ok: false, why: PIC_UNREADABLE }; }
  try {
    const w = bmp.width, h = bmp.height, long = Math.max(w, h);
    if (Math.min(w, h) < PIC.min) return { ok: false, why: `Not sent: ${PIC_LIMITS}; this one is ${w}×${h}.` };
    if (long <= PIC.side && f.size <= PIC.bytes && await pictureType(f)) return { ok: true, blob: f };
    const k = Math.min(1, PIC.side / long), cw = Math.round(w * k), ch = Math.round(h * k);
    if (Math.min(cw, ch) < PIC.min) return { ok: false, why: `Not sent: ${PIC_LIMITS}; this one would be ${cw}×${ch} once made smaller.` };
    const canvas = document.createElement("canvas");
    canvas.width = cw; canvas.height = ch;
    const g = canvas.getContext("2d");
    if (!g) return { ok: false, why: PIC_UNMADE };   // no canvas memory to be had
    const draw = fill => { if (fill) { g.fillStyle = "#fff"; g.fillRect(0, 0, cw, ch); } g.drawImage(bmp, 0, 0, cw, ch); };
    draw(false);
    let type = "image/webp";
    for (const q of PIC.qualities) {
      let blob = await canvasBlob(canvas, type, q);
      if (type === "image/webp" && (!blob || blob.type !== "image/webp")) {   // no WebP encoder (the browser gave PNG) or it failed
        type = "image/jpeg";
        draw(true);   // JPEG has no transparency: white, not black, under a clear PNG
        blob = await canvasBlob(canvas, type, q);
      }
      if (!blob) return { ok: false, why: PIC_UNMADE };   // nothing was encoded: not a size to report
      if (blob.size <= PIC.bytes) return { ok: true, blob };
    }
    return { ok: false, why: "Not sent: this picture is still over 512 KB once made smaller; try a smaller one." };
  } catch (e) {
    return { ok: false, why: PIC_UNMADE };   // a drawing that failed: the canvas could not be had or used
  } finally { if (bmp.close) bmp.close(); }
}
/* A write whose body is bytes, not JSON: the session alone, signing in once when yardd asks, as send does. */
async function sendBytes(method, path, body, done) {
  if (FIXTURES) { toast("fixtures: nothing was sent"); return false; }
  try {
    for (let tried = false; ; tried = true) {
      const opt = { method, headers: { Accept: "application/json" } };
      if (body) { opt.headers["Content-Type"] = "application/octet-stream"; opt.body = body; }
      const r = await fetch(new URL(`api/${path}`, location.href), opt);
      const j = await r.json().catch(() => ({}));
      if (needsSignIn(r, j) && !tried) { await signIn(); continue; }
      if (!r.ok || !j.ok) { toast(`Not sent: ${why(j, r)}`); return false; }
      toast(j.text || done);
      refresh();
      return j;
    }
  } catch (e) { toast(`Not sent: ${e.message}`); return false; }
}
/* ---------- notifications (Amendment 2026-12-05 (9), ticket 37) ----------
   The sheet reads GET /api/push: the key, the four switches and the devices. "Turn on" is a press, since a device grants
   permission only to one: it asks for permission, subscribes with yardd's key and sends the subscription with the label.
   Notifications come only to the console added to the Home Screen; in a browser tab the sheet says how to add it, and
   still lists the devices, holds the switches and sends a test. This browser's own device is the id yardd gave it,
   kept in localStorage: a poll sends it in X-Yard-Visible while the page is in view, so yardd skips this device. */
const PUSH_DEVICE = "yard.push.device";
const LABEL_MAX = 40;   // characters (D-288-1); yardd holds the same
const PUSH_SWITCHES = [
  ["permission", "A role asks to run a command"],
  ["needs_you", "A thread needs you: a question, a post that tags you, a record to confirm"],
  ["alerts", "An alert"],
  ["replies", "Every reply in my threads"],
];
const installed = () => !!((window.matchMedia && window.matchMedia("(display-mode: standalone)").matches) || navigator.standalone === true);
const canPush = () => !!(navigator.serviceWorker && typeof PushManager !== "undefined" && typeof Notification !== "undefined");
/* What a device and browser call themselves, for the label field: "iPhone, Safari"; "This device" when unknown. */
function deviceLabel(ua = String(navigator.userAgent || "")) {
  const device = /iPhone/.test(ua) ? "iPhone" : /iPad/.test(ua) ? "iPad" : /Android/.test(ua) ? "Android" : /Macintosh|Mac OS X/.test(ua) ? "Mac"
    : /Windows/.test(ua) ? "Windows" : /CrOS/.test(ua) ? "Chromebook" : /Linux/.test(ua) ? "Linux" : null;
  let browser = /Edg(e|A|iOS)?\//.test(ua) ? "Edge" : /Firefox\/|FxiOS/.test(ua) ? "Firefox" : /Chrome\/|CriOS/.test(ua) ? "Chrome" : /Safari\//.test(ua) ? "Safari" : null;
  if (!browser && (device === "iPhone" || device === "iPad") && /AppleWebKit/.test(ua)) browser = "Safari";   // a Home Screen app drops "Safari/"
  return device && browser ? `${device}, ${browser}` : device || browser || "This device";
}
/* The label as sent, or why it is refused. */
function labelCheck(v) {
  const t = String(v == null ? "" : v).trim();
  if (!t) return { why: "Name this device" };
  if ([...t].length > LABEL_MAX) return { why: `A name of at most ${LABEL_MAX} characters` };
  return { label: t };
}
/* This browser's device, while yardd still lists it. */
function thisDevice(p = data.push) {
  const id = store.get(PUSH_DEVICE);
  return id && p ? p.devices.find(d => String(d.id) === id) || null : null;
}
function pushSheet() {
  const p = data.push;
  if (!p) {
    actionSheet("Notifications", `<p class="q">${errors.push ? `Could not load: ${esc(errors.push)}` : "Loading…"}</p>`);
    return;
  }
  const mine = thisDevice(p), perm = typeof Notification !== "undefined" ? Notification.permission : null;
  const contact = `<p class="note" id="push-contact">Yard tells the service that carries a notification, Apple's, Google's or Mozilla's, a contact for the sender: <code>push_contact</code> in the config file. That address goes to Apple, Google and Mozilla. The notification itself is encrypted to this device, and holds only the role's name and the thread's title.</p>`;
  let here;
  if (!installed()) here = `<p class="q" id="push-install">Notifications come only to Yard added to the Home Screen. On an iPhone, open Yard in Safari, press Share, then Add to Home Screen, and open Yard from there to turn them on.</p>`;
  else if (!canPush()) here = `<p class="q">This device's browser cannot receive notifications.</p>`;
  else if (mine) here = `<p class="q">On for this device, as ${esc(mine.label)}.</p><button type="button" class="new" data-push="off">Turn off</button>`;
  else if (!p.contact) here = `<p class="q" id="push-nocontact">Notifications cannot be turned on until <code>push_contact</code> is set in the config file: a <code>mailto:</code> address or an <code>https</code> address, which need not be yours.</p>`;
  else here = `${perm === "denied" ? `<p class="q">Notifications are blocked for Yard in this device's settings. Allow them there, then turn them on here.</p>` : ""}
    <div class="field"><label for="push-label">This device <span class="note">Its name in the list below.</span></label><input type="text" id="push-label" maxlength="${LABEL_MAX}" value="${esc(deviceLabel())}"></div>
    <button type="button" class="send" data-push="on">Turn on</button>`;
  // While push to the app is off, its devices are not listed: the explanation stands in their place (app.md, Notifications).
  const shown = p.app_off ? p.devices.filter(d => d.kind !== "apns") : p.devices;
  const devices = shown.length ? `<ul class="devices">${shown.map(d => `<li><span><b>${esc(d.label)}</b>${mine && mine.id === d.id ? " (this device)" : ""}<br><span class="note">${d.last_sent_at ? `Last sent to ${when(d.last_sent_at)}` : "Nothing sent yet"}${d.failing ? `. <span class="bad">Sends are failing</span>` : ""}</span></span>
      <button type="button" class="new" data-push="remove" data-device="${esc(d.id)}" aria-label="Remove ${esc(d.label)}">Remove</button></li>`).join("")}</ul>` : `<p class="note">No device has notifications on.</p>`;
  const switches = PUSH_SWITCHES.map(([k, t]) => `<div class="field"><label class="toggle"><input type="checkbox" role="switch" class="switch" data-pushset="${k}"${p.settings[k] ? " checked" : ""}>${esc(t)}</label></div>`).join("");
  actionSheet("Notifications", `${here}${contact}<h4>Send a notification when</h4>${switches}<h4>Devices</h4>${devices}${p.app_off ? `<p class="note" id="push-app-off">${esc(p.app_off)}</p>` : ""}
    <button type="button" class="new" data-push="test"${shown.length ? "" : " disabled"}>Send a test</button>`);
}
async function openPushSheet() { pushSheet(); await load("push"); if ($("#sheet").open) pushSheet(); }
const keyBytes = b64 => Uint8Array.from(atob(b64.replace(/-/g, "+").replace(/_/g, "/") + "=".repeat((4 - b64.length % 4) % 4)), c => c.charCodeAt(0));
/* Turn on. Nothing is awaited before the permission prompt: a device asks only from a press. */
async function pushOn() {
  const c = labelCheck(($("#push-label") || {}).value);
  if (c.why) { toast(c.why); const i = $("#push-label"); if (i) i.focus(); return; }
  const p = data.push;
  if (!installed() || !canPush() || !p || !p.contact) return;
  if (FIXTURES) { toast("fixtures: nothing was sent"); return; }
  let perm;
  try { perm = await Notification.requestPermission(); } catch (e) { toast(`Not turned on: ${e.message}`); return; }
  if (perm !== "granted") { toast("Not turned on: this device did not allow notifications for Yard"); pushSheet(); return; }
  let sub;
  try {
    const reg = await navigator.serviceWorker.ready;
    const old = await reg.pushManager.getSubscription();
    if (old) await old.unsubscribe();   // made with another key, or for a device yardd no longer lists
    sub = await reg.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: keyBytes(p.public_key) });
  } catch (e) { toast(`Not turned on: ${e.message}`); return; }
  const j = sub.toJSON();
  const done = await send("push/subscriptions", { endpoint: j.endpoint, keys: { p256dh: j.keys.p256dh, auth: j.keys.auth }, label: c.label }, "Notifications are on for this device");
  if (!done) { sub.unsubscribe().catch(() => {}); return; }
  store.set(PUSH_DEVICE, String(done.id));
  await load("push");
  if ($("#sheet").open) pushSheet();
}
/* This browser's subscription ends with its device: turned off here, or removed from the list. */
async function dropSubscription() {
  store.set(PUSH_DEVICE, "");
  try { const reg = navigator.serviceWorker && await navigator.serviceWorker.ready; const sub = reg && await reg.pushManager.getSubscription(); if (sub) await sub.unsubscribe(); } catch { /* yardd no longer sends to it */ }
}
async function pushRemove(id) {
  const mine = String(id) === store.get(PUSH_DEVICE);
  const done = await sendBytes("DELETE", `push/subscriptions/${encodeURIComponent(id)}`, null, mine ? "Notifications are off for this device" : "The device is removed");
  if (!done) return;
  if (mine) await dropSubscription();
  await load("push");
  if ($("#sheet").open) pushSheet();
}
/* Saves go one at a time, each reading the switches when its turn comes, so an older request never lands after a newer one. */
let pushSaving = Promise.resolve();
function pushSwitch() {
  const run = pushSaving.then(pushSave, pushSave);
  pushSaving = run.catch(() => {});
  return run;
}
async function pushSave() {
  const p = data.push;
  if (!p) return;
  const body = {};
  for (const [k] of PUSH_SWITCHES) { const i = $(`[data-pushset="${k}"]`); body[k] = i && typeof i.checked === "boolean" ? i.checked : !!p.settings[k]; }
  const done = await send("push/settings", body, "Saved");
  if (done && done.settings) p.settings = done.settings;
  else if (!done && $("#sheet").open) pushSheet();   // put the switch back as yardd holds it
}
async function pushAct(b) {
  const how = b.dataset.push;
  if (how === "sheet") { await openPushSheet(); return; }
  if (how === "on") { await pushOn(); return; }
  if (how === "off") { const mine = thisDevice(); if (mine) await pushRemove(mine.id); else { await dropSubscription(); pushSheet(); } return; }
  if (how === "remove") { await pushRemove(b.dataset.device); return; }
  if (how === "test" && !b.disabled) await send("push/test", {}, "A test is on its way to every device");
}
/* The icon's badge is the Needs you count, cleared at zero. Set only when the count changes. */
let badgeShown = null;
function syncBadge() {
  if (!data.nav || typeof navigator.setAppBadge !== "function") return;
  const n = Math.max(0, Number(data.nav.needs_you) || 0);
  if (n === badgeShown) return;
  badgeShown = n;
  const set = n > 0 ? navigator.setAppBadge(n) : typeof navigator.clearAppBadge === "function" ? navigator.clearAppBadge() : navigator.setAppBadge(0);
  Promise.resolve(set).catch(() => { badgeShown = null; });
}
/* The service worker shows the notifications; a press on one asks an open console to show its thread. */
if (!FIXTURES && navigator.serviceWorker) {
  navigator.serviceWorker.register("sw.js").catch(() => {});
  navigator.serviceWorker.addEventListener("message", e => { const to = e.data && e.data.open; if (typeof to === "string" && pageRoute(to)) location.hash = to; });
  if (navigator.serviceWorker.startMessages) navigator.serviceWorker.startMessages();
}
/* ---------- files in the box (Amendment 2026-12-06 (12), ticket 44) ----------
   The reply box and the new-thread box take a file, a photo or a pasted image. Each is uploaded when picked and shown in
   the box with its name and a remove control; the post carries the ids. A kept draft keeps its uploaded files with its
   text (D-319-1, 2): `yard.files.<box>` holds {id, name, kind, size}. yardd drops an upload left an hour, so a file yardd
   no longer holds shows as gone, with its remove control, and Send carries the rest. An upload under way or refused is
   this page's alone and is not kept. */
const FILES_OF = k => `yard.files.${k}`, FILE_MAX = 10;
const upFiles = {};          // box -> [{key, name, size, why}]: uploading (no why) or refused (why)
const goneFiles = new Set(); // ids yardd answered 404 for
const probedFiles = new Set();
function filesOf(k) {
  let fs;
  try { fs = JSON.parse(store.get(FILES_OF(k)) || "[]"); } catch { fs = []; }
  return Array.isArray(fs) ? fs.filter(f => f && Number.isInteger(f.id) && typeof f.name === "string") : [];
}
const saveFiles = (k, fs) => store.set(FILES_OF(k), fs.length ? JSON.stringify(fs) : "");
const liveFiles = k => filesOf(k).filter(f => !goneFiles.has(f.id));
const uploading = k => (upFiles[k] || []).some(u => !u.why);
const sizeText = n => n == null ? "" : n < 1024 ? `${n} B` : n < 1048576 ? `${Math.round(n / 1024)} KB` : `${(n / 1048576).toFixed(1)} MB`;
/* Asks yardd whether it still holds each of a draft's files, once a page load for each, or again when `again` (a send
   refused for its files). A 404 is a file gone; anything else, a redirect to the viewer included, is one still held. */
async function probeFiles(k, again) {
  if (FIXTURES) return;
  const ask = filesOf(k).filter(f => again || !probedFiles.has(f.id));
  if (!ask.length) return;
  let changed = false;
  await Promise.all(ask.map(async f => {
    probedFiles.add(f.id);
    try {
      const r = await fetch(new URL(`api/files/${f.id}`, location.href), { method: "HEAD", redirect: "manual" });
      if (r.status === 404 && !goneFiles.has(f.id)) { goneFiles.add(f.id); changed = true; }
    } catch { /* offline: say nothing until a send */ }
  }));
  if (changed && composerCtx().id === k) syncComposer();
}
function boxFilesHtml(c) {
  if (c.id === "none") return "";
  const kept = filesOf(c.id), up = upFiles[c.id] || [];
  if (!kept.length && !up.length) return "";
  if (kept.some(f => !probedFiles.has(f.id))) probeFiles(c.id, false);
  const x = (attr, name) => `<button type="button" class="x" ${attr} aria-label="Remove ${esc(name)}">×</button>`;
  const rows = kept.map(f => goneFiles.has(f.id)
    ? `<li class="gone"><span class="fname">${esc(f.name)}</span><span class="fwhy">is gone: Yard keeps an unsent file an hour</span>${x(`data-unfile="${esc(f.id)}"`, f.name)}</li>`
    : `<li><span class="fname">${esc(f.name)}</span><span class="fsize">${esc(sizeText(f.size))}</span>${x(`data-unfile="${esc(f.id)}"`, f.name)}</li>`)
    .concat(up.map(u => u.why
      ? `<li class="refused"><span class="fname">${esc(u.name)}</span><span class="fwhy">not attached: ${esc(u.why)}</span>${x(`data-unup="${esc(u.key)}"`, u.name)}</li>`
      : `<li class="up"><span class="fname">${esc(u.name)}</span><span class="fsize">uploading…</span>${x(`data-unup="${esc(u.key)}"`, u.name)}</li>`));
  return `<ul class="cfiles" aria-label="Files">${rows.join("")}</ul>`;
}
let upKey = 0;
/* Every file picked is listed at once, as uploading, so Send waits for all of them; then each is uploaded in turn, the
   session alone, signing in once when yardd asks, as sendBytes does. A file removed before its turn is not uploaded. */
async function attachFiles(k, list) {
  const queue = [];
  for (const file of Array.from(list || [])) {
    const u = { key: String(++upKey), name: file.name || "image", size: file.size };
    (upFiles[k] = upFiles[k] || []).push(u);
    const count = liveFiles(k).length + upFiles[k].filter(x => !x.why).length;
    if (count > FILE_MAX) u.why = `a post takes at most ${FILE_MAX} files`;
    else if (FIXTURES) {   // the page with fixtures sends nothing: the file is listed in the box, not uploaded
      upFiles[k] = upFiles[k].filter(x => x !== u);
      saveFiles(k, filesOf(k).concat({ id: 1e6 + Number(u.key), name: u.name, kind: "file", size: u.size }));
    } else queue.push([u, file]);
  }
  if (composerCtx().id === k) syncComposer();
  for (const [u, file] of queue) {
    if (!(upFiles[k] || []).includes(u)) continue;   // removed while it waited
    try {
      for (let tried = false; ; tried = true) {
        const r = await fetch(new URL("api/files", location.href), { method: "POST", body: file,
          headers: { Accept: "application/json", "Content-Type": "application/octet-stream", "X-Yard-File-Name": encodeURIComponent(u.name) } });
        const j = await r.json().catch(() => ({}));
        if (needsSignIn(r, j) && !tried) { await signIn(); continue; }
        if (!r.ok || j.id == null) { u.why = why(j, r); break; }
        const kept = upFiles[k].includes(u);   // not removed while it uploaded
        upFiles[k] = upFiles[k].filter(x => x !== u);
        if (kept) saveFiles(k, filesOf(k).concat({ id: j.id, name: j.name, kind: j.kind, size: j.size }));
        probedFiles.add(j.id);
        break;
      }
    } catch (e) { u.why = e.message; }
    if (u.why) toast(`${u.name} not attached: ${u.why}`);
    if (composerCtx().id === k) syncComposer();
  }
}
function removeFile(k, d) {
  if (d.unfile) saveFiles(k, filesOf(k).filter(f => String(f.id) !== d.unfile));
  else upFiles[k] = (upFiles[k] || []).filter(u => u.key !== d.unup);
  syncComposer();
  const ta = $("#reply-text"); if (ta) ta.focus();
}
const doneButton = id => `<button type="button" class="new" data-done="${esc(id)}"><span aria-hidden="true">✓</span> Done</button>`;
const muteLabel = t => `<button type="button" class="new" data-mute="${esc(t.id)}" data-muted="${t.muted}">${t.muted ? "Unmute" : "Mute"}</button>`;
function moreSheet(id) {
  const t = data[`topics/${id}`];
  if (!t) return;
  const pic = `<button type="button" class="new" data-picture="sheet">Your picture</button>`;
  const sum = `<button type="button" class="new" data-sum="${esc(t.id)}">${state.shown.has(Number(t.id)) ? "Hide summary" : "Summarise"}</button>`;
  // Under 900px the bar has no room for the place and the members: they are the sheet's first lines.
  const lead = wide() ? "" : `<p class="where sheetplace">${placeLink(t)}</p><p class="where">${esc(andList(membersOf(t).map(nameOf)))}</p>`;
  actionSheet(t.title, t.state === "open"
    ? `<button type="button" class="new" data-rename="${esc(t.id)}">Rename</button><button type="button" class="new" data-move="${esc(t.id)}">Move</button>${sum}${muteLabel(t)}${doneButton(t.id)}${pic}`
    : `${sum}<button type="button" class="new" data-continue="${esc(t.id)}">Continue in a new thread</button>${pic}`, lead);
}
/* Pressing the bar's marks: every member, by mark and name. */
function peopleSheet(id) {
  const t = data[`topics/${id}`];
  if (!t) return;
  const ms = membersOf(t);
  actionSheet(`${ms.length} ${ms.length === 1 ? "member" : "members"}`, `<ul class="peoplelist">${ms.map(m => `<li>${mark(m, true)}<span>${esc(nameOf(m))}</span></li>`).join("")}</ul>`);
}
/* A long press on a row: the action a swipe gives. */
function rowSheet(id) {
  const t = rowTopic(id);
  if (!t || t.state !== "open") return;
  actionSheet(t.title, muteLabel(t));
}
/* A post's menu (Amendment 2026-12-07 (20), "A post's actions"). From 900px it is a menu beside the post: at the pointer
   for a right click, under the bar's ⋯ for ⋯, the menu key or Shift+F10, kept inside the window. Under 900px a long press,
   the menu key or Shift+F10 open the same rows as a sheet of compact rows. Rows: Quote, only when text in the post is
   selected, at every width, Reply, Copy text, Copy link. */
const postIn = id => { const t = state.open && state.open.kind === "topic" ? data[`topics/${state.open.id}`] : null; return t ? { t, p: t.posts.find(p => String(p.id) === String(id)) } : null; };
const MAC = () => /Mac|iPhone|iPad/.test((typeof navigator !== "undefined" && (navigator.platform || navigator.userAgent)) || "");
/* The rows of a post's menu, in order: [what, label, key, data attribute], or null for a post that has none. */
function postRows(id) {
  const o = postIn(id);
  if (!o || !o.p || o.p.kind === "event" || o.p.kind === "closed") return null;
  const q = selectedQuote();
  sheetQuote = q && String(q.pid) === String(o.p.id) ? q : null;
  const pid = esc(o.p.id);
  return [sheetQuote ? ["quote", "Quote", "Q", `data-quote="sheet"`] : null,
    canReply(o.p, o.t) ? ["reply", "Reply", "R", `data-replyto="${pid}"`] : null,
    ["copy", "Copy text", MAC() ? "⌘C" : "Ctrl+C", `data-copy="${pid}"`],
    ["link", "Copy link", "", `data-copylink="${pid}"`]].filter(Boolean);
}
function postSheet(id) {
  const rows = postRows(id), o = rows && postIn(id);
  if (!rows) return false;
  closeMenu(false);
  actionSheet(`${nameOf(o.p.sender)}, ${when(o.p.at)}`, rows.map(([icon, label, , attrs]) => `<button type="button" class="srow" ${attrs}>${ICON[icon]}<span>${label}</span></button>`).join(""), "", " rows");
  return true;
}
const menuEl = () => $("#pmenu");
const menuOpen = () => !!state.menu;
/* Where the menu goes: at the pointer { x, y }, or under the ⋯ whose box is `under`, its right edge at the ⋯'s; above it
   when there is no room below. Always 8px inside the window. */
function placeMenu(at, w, h, vw, vh) {
  let left, top;
  if (at.under) {
    left = at.under.right - w;
    top = at.under.bottom + 4 + h <= vh - 8 ? at.under.bottom + 4 : at.under.top - 4 - h;
  } else {
    left = at.x + w <= vw - 8 ? at.x : at.x - w;
    top = at.y + h <= vh - 8 ? at.y : at.y - h;
  }
  return { left: Math.round(Math.max(8, Math.min(left, vw - w - 8))), top: Math.round(Math.max(8, Math.min(top, vh - h - 8))) };
}
/* Opens the post's menu from 900px. `at`: { x, y } for a right click; else under the post's ⋯. `keyed`: a key opened it,
   so the contextmenu event the same key sends does not move it. */
function openMenu(id, at, keyed) {
  const rows = postRows(id), m = menuEl();
  if (!rows || !m) return false;
  if ($("#sheet").open) $("#sheet").close();
  const was = state.menu;
  state.menu = { pid: String(id), keyed: keyed ? Date.now() : 0, back: was && String(was.pid) === String(id) ? was.back : document.activeElement !== document.body ? document.activeElement : null };
  m.innerHTML = rows.map(([icon, label, key, attrs]) => `<button type="button" role="menuitem" tabindex="-1" class="mrow" ${attrs}>${ICON[icon]}<span class="ml">${label}</span>${key ? `<kbd>${key}</kbd>` : ""}</button>`).join("");
  m.dataset.pid = String(id);
  m.hidden = false;
  syncMenuPost(was);
  const dots = document.querySelector(`#post-${id} [data-pmenu]`), r = at || (dots && dots.getBoundingClientRect ? { under: dots.getBoundingClientRect() } : { x: 8, y: 8 });
  const pos = placeMenu(r, m.offsetWidth || 200, m.offsetHeight || 180, window.innerWidth || 1280, window.innerHeight || 800);
  m.style.left = `${pos.left}px`; m.style.top = `${pos.top}px`;
  const first = m.querySelector('[role="menuitem"]');
  if (first) first.focus({ preventScroll: true });
  return true;
}
/* The post whose menu is open keeps its bar and tint, and its ⋯ says so; a redraw keeps both (postHtml). */
function syncMenuPost(was) {
  const set = (id, on) => {
    const post = id == null ? null : document.querySelector(`#post-${id}`);
    if (post && post.classList) post.classList.toggle("menu-on", on);
    const dots = post && post.querySelector ? post.querySelector("[data-pmenu]") : null;
    if (dots && dots.setAttribute) dots.setAttribute("aria-expanded", String(on));
  };
  if (was && (!state.menu || was.pid !== state.menu.pid)) set(was.pid, false);
  if (state.menu) set(state.menu.pid, true);
}
/* Closes the menu; `refocus`: give focus back to where it was when the menu opened (Escape, a row that copies). */
function closeMenu(refocus) {
  const was = state.menu, m = menuEl();
  if (!was) return;
  state.menu = null;
  if (m) { m.hidden = true; m.innerHTML = ""; }
  syncMenuPost(was);
  if (!refocus) return;
  const back = was.back && was.back.isConnected !== false && was.back.focus ? was.back : document.querySelector(`#post-${was.pid}`);
  if (back && back.focus) back.focus({ preventScroll: true });
}
/* The keys of an open menu: the arrows, Home and End move through it, Enter and Space act, Escape and Tab close it, and
   Q, R and ⌘C (Ctrl+C) do what their row does (D-389-1). They do nothing while the menu is closed. */
function menuKey(e) {
  const m = menuEl(), items = m && m.querySelectorAll ? [...m.querySelectorAll('[role="menuitem"]')] : [];
  const k = e.key, at = items.indexOf(document.activeElement);
  const press = sel => { const b = m.querySelector(sel); if (b) { e.preventDefault(); b.click(); } };
  if (k === "Escape") { e.preventDefault(); closeMenu(true); return; }
  if (k === "Tab") { closeMenu(false); return; }
  if (k === "ArrowDown" || k === "ArrowUp" || k === "Home" || k === "End") {
    e.preventDefault();
    if (!items.length) return;
    const i = k === "Home" ? 0 : k === "End" ? items.length - 1 : (at + (k === "ArrowDown" ? 1 : at < 0 ? 0 : -1) + items.length) % items.length;
    items[i].focus({ preventScroll: true });
    return;
  }
  if (k === "Enter" || k === " ") { if (at >= 0) { e.preventDefault(); items[at].click(); } return; }
  if ((e.metaKey || e.ctrlKey) && !e.altKey && !e.shiftKey && (k === "c" || k === "C")) { press("[data-copy]"); return; }
  if (e.metaKey || e.ctrlKey || e.altKey) return;
  if (k === "q" || k === "Q") press("[data-quote]");
  else if (k === "r" || k === "R") press("[data-replyto]");
}
async function copyPost(id) {
  const o = postIn(id);
  if (!o || !o.p) return;
  try { await navigator.clipboard.writeText(String(o.p.text || headOf(o.p))); toast("Copied"); }
  catch (e) { toast("Could not copy"); }
}
/* A post's address: the thread's address with /post/<id> after it. Opening it opens the thread at the post (jumpTo). */
const postLink = (t, id) => `${String(location.href).split("#")[0]}#${routeOf(state.view, { kind: "topic", id: String(t.id) }, false)}/post/${encodeURIComponent(id)}`;
async function copyLink(id) {
  const o = postIn(id);
  if (!o || !o.p) return;
  try { await navigator.clipboard.writeText(postLink(o.t, o.p.id)); toast("Link copied"); }
  catch (e) { toast("Could not copy"); }
}
/* Opening a post's address: once the thread is drawn, it is scrolled to the post, which is marked for 2 seconds. A post
   the thread does not hold opens the thread at its top, with no mark, and says so (D-389-1). A thread not found shows
   what any thread's address that is not found shows. */
const MARK_MS = 2000;
function jumpTo() {
  const j = state.jump, o = state.open, t = j && o && o.kind === "topic" && String(o.id) === j.topic ? data[`topics/${o.id}`] : null;
  if (!t || String(t.id) !== j.topic) return;
  const posts = standPosts();
  if (!posts) return;
  state.jump = null;
  const p = t.posts.find(x => Number(x.id) === j.post);
  if (!p) {
    if (canMeasure()) scrollBox(posts).scrollTop = 0;
    stand.behind = false; syncNewButton();
    toast("That post is not in this thread.");
    return;
  }
  const el = document.querySelector(`#post-${p.id}`) || document.querySelector(`[data-answer="${p.id}"]`);
  // Centred; a post taller than most of the thread's height opens at its top, so its start is what shows.
  const tall = el && canMeasure() && el.getBoundingClientRect && el.getBoundingClientRect().height > (scrollBox(posts) === document.scrollingElement ? window.innerHeight : scrollBox(posts).clientHeight) * 0.8;
  if (el && el.scrollIntoView) el.scrollIntoView({ block: tall ? "start" : "center" });
  state.marked = { id: p.id, until: Date.now() + MARK_MS };
  if (el && el.classList) el.classList.toggle("marked", true);
  clearTimeout(jumpTo.h);
  jumpTo.h = setTimeout(() => {
    const m = state.marked;
    state.marked = null;
    const e = m && (document.querySelector(`#post-${m.id}`) || document.querySelector(`[data-answer="${m.id}"]`));
    if (e && e.classList) e.classList.toggle("marked", false);
    if (el && el.classList) el.classList.toggle("marked", false);
  }, MARK_MS);
}
/* A press on a quote line. The quoted post is one of the open thread's own, so the page lands on it and marks it as a
   post's address does (jumpTo); in a chat (Direct, a channel) the rows then load back to the thread's (loadBackTo). */
function goToQuote(id) {
  const o = state.open;
  if (!o || o.kind !== "topic") return;
  state.jump = { topic: String(o.id), post: Number(id) };
  jumpTo();
  if (chatView()) { chatOlder.want = String(o.id); loadBackTo(); }
}
const rowTopic = id => [data[listSource()], listOlder.name === listSource() ? listOlder : null, data[`topics/${id}`], { topics: chatOlder.topics }].flatMap(d => d ? d.topics || [d] : []).find(t => String(t.id) === String(id));
/* A title is one line of 1 to 120 bytes after trimming, as yardd takes it. */
const titleOf = () => { const i = $("#rn-title"); return i ? i.value.trim() : ""; };
function renameSheet(id) {
  const t = data[`topics/${id}`];
  if (!t) return;
  openSheet(`<h3 id="sheet-title">Rename this thread</h3><div class="field"><label for="rn-title">Title</label><input type="text" id="rn-title" value="${esc(t.title)}"></div>`,
    () => send(`topics/${t.id}/title`, { title: titleOf() }, "Renamed"), "Rename", true, () => {
      const v = titleOf();
      if (v && !/\n/.test(v) && new TextEncoder().encode(v).length <= 120) return true;
      $("#rn-title").focus(); toast(v ? "Keep the title under 120 characters" : "Give it a title"); return false;
    });
}
/* Done: the board's close, one press, no confirm (Amendment 2026-12-06 (10)). */
async function done(id) {
  if ($("#sheet").open) $("#sheet").close();
  const sent = await send(`topics/${id}/close`, {}, "Done");
  if (sent) draft.set(String(id), "");
}
function moveSheet(id) {
  const t = data[`topics/${id}`];
  if (!t) return;
  const from = t.work ? placeOf(t) : "General";
  const choices = works().filter(w => w.kind === "work" && !w.hidden && w.slug !== t.work).map(w => [w.slug, w.name]).concat(t.work ? [["", "General"]] : []);
  openSheet(`<h3 id="sheet-title">Move to a channel</h3><p class="q">It leaves ${esc(from)} and shows in the list of the channel you pick.</p>
    <fieldset class="pick"><legend class="q">Move it to</legend>${choices.map(([v, l], i) => `<label class="choice"><input type="radio" name="pick" value="${esc(v)}" ${i === 0 ? "checked" : ""}>${esc(l)}</label>`).join("")}</fieldset>`,
    v => send(`topics/${t.id}/place`, v ? { work: v } : { general: true }, "Moved"), "Move", true);
}
/* Restart a role, restart the workers and stop a lane ask first, as before the rewrite; pause and resume are one press. */
const picker = items => `<fieldset class="pick"><legend class="q">Pick one</legend>${items.map(([v, meta, on], i) =>
  `<label class="choice"><input type="radio" name="pick" value="${esc(v)}" ${on || (i === 0 && !items.some(x => x[2])) ? "checked" : ""}>${esc(v)} <span class="meta">${esc(meta)}</span></label>`).join("")}</fieldset>`;
const stopWhy = () => { const t = $("#sl-why"); return t ? t.value.replace(/\s+/g, " ").trim() : ""; };
async function sheetForAction(k, lane) {
  const need = { "restart-role": "roles", "stop-lane": "tickets" }[k];
  if (need && !data[need]) await load(need);
  if (need && !data[need]) { toast(`Could not load ${need}`); return; }
  const H = {
    "restart-role": ["Restart a role", `<p>Stops the role's current session. It starts again the next time something is addressed to it. Nothing on the board is lost. Lanes keep running.</p>`
      + (need === "roles" ? picker(data.roles.roles.map(r => [r.name, r.doing || ""])) : "")],
    "restart-workers": ["Restart yardd's workers", `<p>The worker process on each connected lane host restarts itself. Running jobs keep running: they outlive the worker, which picks them up again when it reconnects. A host that is not connected is named in the answer. The store is not touched.</p>`],
    "stop-lane": ["Stop a lane", `<p>The lane's current job is cancelled and the ticket is parked with the reason "stopped by you". Its worktree and PR stay.</p>`
      + (need === "tickets" ? picker(data.tickets.tickets.filter(t => t.group === "flight" || t.group === "parked").map(t => [t.id, t.position, t.id === lane])) : "")
      + `<div class="field"><label for="sl-why">Why are you stopping it? <span class="note">Flywheel is told, and the ticket's record keeps it.</span></label><textarea id="sl-why" rows="2"></textarea></div>`]
  }[k];
  if (!H) return;
  openSheet(`<h3 id="sheet-title">${H[0]}</h3>${H[1]}`, v => {
    const body = k === "restart-role" ? { role: v } : k === "stop-lane" ? { ticket: v, why: stopWhy() } : {};
    return send(`actions/${k}`, body, `${H[0]}${v ? " " + v : ""}: recorded on the board`, true);
  }, "Confirm", false, k !== "stop-lane" ? null : () => {
    if (stopWhy()) return true;
    $("#sl-why").focus(); toast("Say why you are stopping it"); return false;
  });
}
/* Pause asks why: roles see the reason, and Resume shows it again. One line, at most 200 bytes, as yardd takes it. */
const reasonOf = () => { const t = $("#pz-why"); return t ? t.value.replace(/\s+/g, " ").trim() : ""; };
function pauseSheet() {
  openSheet(`<h3 id="sheet-title">Pause yard</h3><p class="q">New work stops starting. Work already running finishes.</p>
    <div class="field"><label for="pz-why">Why are you pausing? <span class="note">Roles see this, and Resume shows it to you again.</span></label><textarea id="pz-why" rows="2"></textarea></div>`,
  () => send("actions/pause", { reason: reasonOf() }, "Yard paused", true), "Pause yard", true, () => {
    const r = reasonOf();
    if (!r) { $("#pz-why").focus(); toast("Say why you are pausing"); return false; }
    if (new TextEncoder().encode(r).length > 200) { $("#pz-why").focus(); toast("Keep the reason under 200 characters"); return false; }
    return true;
  });
}
/* "Not what I said": the role's record of an answer in the owner's name stops counting (identities.md section 4a). */
function retractSheet(id) {
  const a = ((data.system || {}).recorded_answers || []).find(x => x.decision === id);
  openSheet(`<h3 id="sheet-title">Not what you said?</h3>${a ? `${mdHtml(a.text, null, "said")}<p class="q">Recorded by ${esc(nameOf(a.role))}.</p>` : ""}
    <p>The answer stops counting. A ticket it let go on that has not merged waits on you again, and ${a ? esc(nameOf(a.role)) : "the role"} is told.</p>`,
  () => send(`decisions/${encodeURIComponent(id)}/retract`, {}, "Retracted"), "Not what I said", true);
}

/* "Confirm": a pending record approves what it names from now on, and each role it is for is told. A one-use write,
   of the tier of an answer to a keep-list question. */
function confirmAnswerSheet(id) {
  const a = ((data.system || {}).recorded_answers || []).find(x => x.decision === id);
  openSheet(`<h3 id="sheet-title">Is this what you said?</h3>${a ? `${mdHtml(a.text, null, "said")}<p class="q">Recorded by ${esc(nameOf(a.role))}. Asked: ${esc(a.asked || "not recorded")}. It covers ${esc(a.covers || "what was asked")}. ${esc(lifeWords(a))}.</p>` : ""}
    <p>Once confirmed it counts as your answer${a && a.keep_list ? `, the keep-list item ${esc(a.keep_list)} included` : ""}, and ${a && (a.for || []).length ? esc(andList(a.for.map(nameOf))) : "the roles it is for"} can act on it.</p>`,
  () => send(`decisions/${encodeURIComponent(id)}/confirm`, {}, "Confirmed", true), "Confirm");
}
/* "End": the answer was right and is over. A session write. */
function endAnswerSheet(id) {
  const a = ((data.system || {}).recorded_answers || []).find(x => x.decision === id);
  openSheet(`<h3 id="sheet-title">End this answer?</h3>${a ? `${mdHtml(a.text, null, "said")}<p class="q">Recorded by ${esc(nameOf(a.role))}. ${esc(lifeWords(a))}.</p>` : ""}
    <p>It stops counting from now. What was done under it stands. Use "Not what I said" instead if it was never your answer.</p>`,
  () => send(`decisions/${encodeURIComponent(id)}/end`, {}, "Ended"), "End", true);
}

/* g then t: a box that takes a ticket number and opens its page, or says in one line that there is no such ticket. */
function ticketBox() {
  gtTurn++;
  $("#sheet-body").innerHTML = `<h3 id="sheet-title">Open a ticket</h3>
    <div class="field"><label for="gt-num">Ticket number <span class="note">Such as 49 or t-49.</span></label><input type="text" id="gt-num" inputmode="numeric" autocomplete="off"></div>
    <p class="formline q" id="gt-line" role="status"></p>
    <div class="acts"><button type="button" class="new" data-sheet="cancel">Cancel</button><button type="button" class="send" data-goticket>Open</button></div>`;
  $("#sheet").showModal();
  $("#gt-num").focus();
}
let gtTurn = 0;   // each ticket box takes a turn; a lookup answers only the box it was asked from
async function goTicket() {
  const box = $("#gt-num"), turn = gtTurn, m = String(box.value).trim().match(/^(?:t-)?(\d+)$/i);
  const live = () => turn === gtTurn && $("#sheet").open && $("#sheet-body").innerHTML.includes('id="gt-num"');   // cancelled, escaped or replaced by another sheet: not live
  const say = text => { if (!live()) return; $("#gt-line").textContent = text; box.focus(); };
  if (!m) { say("Type a ticket number, such as 49."); return; }
  const id = `t-${Number(m[1])}`;
  try {
    const r = await getJSON(source(`tickets/${id}`));
    if (r.status === 404) { ticketIds.set(id, false); say(`There is no ticket ${id}.`); return; }
    if (!r.ok) throw new Error(`HTTP ${r.status}`);
  } catch (e) { say(`Could not look up ${id}: ${e.message}`); return; }
  ticketIds.set(id, true);
  if (!live()) return;
  $("#sheet").close();
  navigate(state.view, { kind: "t", id });
}

/* ---------- quoting a part of a post (Amendment 2026-12-07 (17)) ----------
   Text selected inside one post of the open thread shows Quote beside it: just below the selection under 900px, clear
   of the system's own selection menu, and above it from 900px, where the post's menu key and a right click offer it
   too. Quote writes the text into the box as a Markdown quote after what is already there, and the reply answers the
   post of the last part quoted. */
const QUOTE_CUT = 2000, QUOTE_END = "> …";
const cpBytes = ch => { const c = ch.codePointAt(0); return c < 0x80 ? 1 : c < 0x800 ? 2 : c < 0x10000 ? 3 : 4; };
/* The text as written into the box: each line starting "> ". Past 2,000 bytes it is cut at the last line end that
   leaves room for a last line "> …", or, where no line end does, at the last whole character that does. */
function quoteBlock(text) {
  const q = String(text).replace(/\r\n?/g, "\n").replace(/^\n+|\s+$/g, "").split("\n").map(l => "> " + l).join("\n");
  if (utf8(q) <= QUOTE_CUT) return q;
  const room = QUOTE_CUT - utf8("\n" + QUOTE_END);
  let n = 0, bytes = 0;   // n: UTF-16 units of the whole characters that fit in room
  for (const ch of q) { const b = cpBytes(ch); if (bytes + b > room) break; bytes += b; n += ch.length; }
  const nl = q[n] === "\n" ? n : q.lastIndexOf("\n", n - 1);
  return q.slice(0, nl > 0 ? nl : n) + "\n" + QUOTE_END;
}
const elOf = n => n && (n.nodeType === 1 ? n : n.parentElement);
/* What the selection quotes: { pid, text, rect }, or null when it holds no text, runs over two posts, or is not in a post
   of the thread the box replies to (in Direct, a post of another thread is quoted from that thread, opened). */
function selectedQuote() {
  const s = document.getSelection ? document.getSelection() : null;
  if (!s || s.isCollapsed || !s.rangeCount) return null;
  const text = String(s);
  if (!text.trim()) return null;
  const a = elOf(s.anchorNode), f = elOf(s.focusNode);
  const pa = a && a.closest && a.closest("#posts .post"), pf = f && f.closest && f.closest("#posts .post");
  if (!pa || pa !== pf) return null;
  const o = postIn(pa.dataset.pid), ta = $("#reply-text");
  if (!o || !o.p || o.p.kind === "event" || o.p.kind === "closed") return null;
  if (!ta || !ta.dataset || ta.dataset.draft !== String(o.t.id)) return null;
  return { pid: o.p.id, text, rect: s.getRangeAt(0).getBoundingClientRect() };
}
let quoting = null, quoteHide = null, sheetQuote = null;   // quoting: what the Quote control beside the selection writes
/* Shows Quote beside the selection, or hides it. A selection that goes empty hides it a moment later, so the press that
   cleared it on a phone still lands on the control. */
function placeQuote() {
  const b = $("#quote"), q = selectedQuote();
  if (!b) return;
  if (!q) { if (quoting && quoteHide == null) quoteHide = setTimeout(hideQuote, 300); return; }
  clearTimeout(quoteHide); quoteHide = null;
  quoting = q;
  b.hidden = false;
  const r = q.rect, h = b.offsetHeight || 44, w = b.offsetWidth || 80, vw = window.innerWidth || 390, vh = window.innerHeight || 0;
  const side = wide() && r.top - h - 8 >= 8 ? "above" : "below";
  let top = side === "above" ? r.top - h - 8 : r.bottom + (wide() ? 8 : 28);
  if (vh) top = Math.max(8, Math.min(top, vh - h - 8));
  b.dataset.side = side;
  b.style.top = `${Math.round(top)}px`;
  b.style.left = `${Math.round(Math.max(16, Math.min(r.left + r.width / 2 - w / 2, vw - w - 16)))}px`;
}
function hideQuote() {
  clearTimeout(quoteHide); quoteHide = null; quoting = null;
  const b = $("#quote");
  if (b) b.hidden = true;
}
/* Writes the quote after what is in the box, with an empty line between and one after, puts the cursor after it, and
   makes the reply answer that post. The selection is cleared. */
function quoteInto(q) {
  const ta = $("#reply-text"), o = q && postIn(q.pid);
  if (!ta || !o || !o.p || ta.dataset.draft !== String(o.t.id)) return;
  const kept = ta.value.replace(/\s+$/, "");
  ta.value = (kept ? kept + "\n\n" : "") + quoteBlock(q.text) + "\n\n";
  draft.set(ta.dataset.draft, ta.value);
  state.sel = o.p.id;
  const s = document.getSelection ? document.getSelection() : null;
  if (s && s.removeAllRanges) s.removeAllRanges();
  hideQuote(); sheetQuote = null;
  renderOpen(false); syncComposer();
  const box = $("#reply-text");
  box.focus();
  if (box.setSelectionRange) box.setSelectionRange(box.value.length, box.value.length);
}
document.addEventListener("selectionchange", () => { if (!$("#sheet").open) placeQuote(); });
/* A press on Quote, or on a post's bar, must not move the selection or the focus before its click: Quote in the menu ⋯
   opens needs the selection. A press outside an open post's menu closes it; ⋯ itself opens and closes it on its click. */
document.addEventListener("mousedown", e => {
  const t = e.target && e.target.closest ? e.target : null;
  if (t && t.closest("#quote, .pbar button")) e.preventDefault();
  if (state.menu && !(t && t.closest("#pmenu, [data-pmenu]"))) closeMenu(false);
});

/* ---------- writes from the composer ---------- */
const slugOf = name => name.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-+|-+$/g, "");
const oneLine = s => s.trim() && !/\n/.test(s) && new TextEncoder().encode(s).length <= 140;
/* ---------- a send that got no answer (console-api.md, "A send that got no answer"; D-319-1, 2) ----------
   The draft stays, with its files, and Send is off until the page has read back whether yardd took it: a post by the
   owner at or after the send, with the draft's text and the draft's set of file ids, means it did. Else "This may not
   have sent." and Send is on again. A read that fails leaves Send off and is tried on the next refresh. */
const unsure = {};   // box -> {text, files, started, path, thread, answer, mine, reading, failed, maybe}
const held = k => !!unsure[k] && !unsure[k].maybe;
const sameIds = (a, b) => a.length === b.length && a.every(id => b.includes(id));
const sentPost = (p, u) => p.sender === OWNER && p.at >= u.started && sameIds((p.files || []).map(f => f.id), u.files)
  && (u.answer ? p.kind === "answer" && (!u.text || String(p.text || "").trim().endsWith(u.text)) : String(p.text || "").trim() === u.text);
async function readJSON(name) {
  const r = await getJSON(source(name));
  if (!r.ok) throw new Error(`HTTP ${r.status}`);
  return JSON.parse(await r.text());
}
/* The id of the thread holding the post the draft sent, or null; throws when yardd cannot be read. */
async function findSent(u) {
  const m = /^topics\/(\d+)\/reply$/.exec(u.path);
  if (m || u.answer) { const t = await readJSON(`topics/${m ? m[1] : u.thread}`); return t.posts.some(p => sentPost(p, u)) ? t.id : null; }
  // A new thread: the newest page of the owner's list, as the page reads it, then each thread that starts with the text.
  const rows = (await readJSON("topics?all=1&state=any")).topics.filter(r => u.text.startsWith(String(r.root_text || "").trim())).slice(0, 5);
  for (const r of rows) { const t = await readJSON(`topics/${r.id}`); if (t.posts[0] && sentPost(t.posts[0], u)) return t.id; }
  return null;
}
const showUnsure = k => { if (composerCtx().id === k) syncComposer(); };
async function readBack(k) {
  const u = unsure[k];
  if (!u || u.reading) return;
  u.reading = true; u.failed = false; u.maybe = false; showUnsure(k);
  let topic;
  try { topic = await findSent(u); }
  catch { u.reading = false; u.failed = true; showUnsure(k); return; }
  u.reading = false;
  if (topic == null) { u.maybe = true; showUnsure(k); if (u.files.length) probeFiles(k, true); return; }
  delete unsure[k];
  settleSent(u, topic);
  refresh();
}
/* What a send that yardd took leaves behind: the files it carried, the draft if unchanged, the quote and the pick. */
function settleSent(u, topic) {
  const k = u.box;
  saveFiles(k, filesOf(k).filter(f => !u.files.includes(f.id)));
  // Clear only what was sent: a box edited while the request was out keeps its newer text and draft.
  const box = $("#reply-text"), now = box && box.dataset.draft === k ? box.value : draft.get(k);
  if (now.trim() === u.text) { draft.set(k, ""); if (box && box.dataset.draft === k) box.value = ""; }
  // Clear what this request carried, and only if the owner is still in the composer it was sent from.
  if (composerCtx().id === k) {
    if (state.sel === u.mine.sel) state.sel = null;
    if (state.pick && state.pick.key === u.mine.pick) state.pick = null;
  }
  if (u.isNew && topic != null) { state.continues = null; navigate(state.view, { kind: "topic", id: String(topic) }); }
  else if (composerCtx().id === k) syncComposer();
}
async function sendComposer(b) {
  const c = composerCtx(), ta = $("#reply-text"), text = ta.value.trim();
  if (b.disabled || held(c.id)) return;
  delete unsure[c.id];   // a press on Send after "This may not have sent." is the owner's word to send again
  if (uploading(c.id)) { toast("Wait for the files to finish uploading"); return; }
  const files = liveFiles(c.id).map(f => f.id);
  let path, body, done, signed = false;
  if (state.pick && c.thread) {
    const q = c.thread.posts.find(p => p.id === state.pick.post);
    path = `questions/${state.pick.post}/answer`; body = text ? { option: state.pick.key, text } : { option: state.pick.key }; done = "Answer sent";
    signed = q && q.id === c.thread.id && !!c.thread.keep_list;   // a keep-list answer is signed: the challenge is fetched on this press
  } else {
    // Files alone make a reply; a new thread needs text, as its first line is its title (D-319-1, 1).
    if (!text && (c.isNew || !files.length)) { ta.focus(); toast("Write something first"); return; }
    // The picks still whole in the box say where it goes; the box's own text is what was typed (a pick lives in it).
    const named = boxFor(c, { text: ta.value, picks: boxOf(c.id).picks }), { tags, cc } = namesOf(named);
    if (c.isNew) {
      path = "topics"; done = "Thread started";
      body = { text, ...newThreadTo(named), continues: state.continues ? state.continues.id : null };
    } else if (c.direct) {
      // With a standing topic the reply goes to it (roles.md section 10), whatever other threads are open; a post of a
      // split-out thread picked with its Reply control is answered in that thread, which is the open one.
      const first = data[`direct/${c.direct}`] || {}, standing = first.standing;
      if (standing != null) { path = `topics/${standing}/reply`; body = { text, reply_to: null, tags, cc }; done = "Sent"; }
      else {
        // Until the role has a standing topic (roles.md R17), writing on its page replies in the newest open thread with it,
        // by when it started, and starts a note with it only when none is open (console-api.md, the Direct composer).
        const newestOf = ts => ts.filter(t => t.state === "open").reduce((a, t) => !a || Number(t.id) > Number(a.id) ? t : a, null);
        let newest = newestOf((state.view === `dm/${c.direct}` ? chatTopics(first) : first.topics || []));
        // Pages are by when a thread started, newest first: the first page holding an open thread holds the newest one, so
        // read on past the pages held until one does, without keeping them.
        let next = state.view === `dm/${c.direct}` && chatOlder.topics.length ? chatOlder.next : first.next_before;
        try {
          while (!newest && next != null) { const j = await chatPage(`direct/${c.direct}`, next); newest = newestOf(j.topics || []); next = j.next_before; }
        } catch (err) { toast(`Could not look for an open thread: ${err.message}`); return; }
        if (newest) { path = `topics/${newest.id}/reply`; body = { text, reply_to: null, tags, cc }; done = "Sent"; }
        else { path = "topics"; body = { text, work: null, to: c.direct, tags, cc, continues: null }; done = "Thread started"; }
      }
    } else if (c.channel) {
      path = "topics"; done = "Thread started";
      body = c.work ? { text, work: c.work, to: null, tags, cc, continues: null } : { text, ...newThreadTo({ text: named.text, picks: named.picks.filter(p => !isChan(p)) }), continues: null };
    } else if (c.thread) {
      path = `topics/${c.thread.id}/reply`; body = { text, reply_to: state.sel, tags, cc }; done = "Sent";
    } else return;
  }
  if (!text && path === "topics") { ta.focus(); toast("Write something first"); return; }   // a new thread with no topic to reply in
  if (files.length) body.files = files;
  b.disabled = true;
  const mine = { sel: state.sel, pick: state.pick && state.pick.key }, started = Date.now();
  const u = { box: c.id, text, files, started, path, mine, isNew: !!c.isNew, answer: !!state.pick && !!c.thread, thread: c.thread && c.thread.id };
  const sent = await send(path, body, done, signed).finally(() => { b.disabled = false; });
  if (!sent && noAnswer) { unsure[c.id] = u; await readBack(c.id); return; }
  // A send refused for its files: ask again which yardd still holds, so the gone ones show and the next Send carries the rest.
  if (!sent) { if (files.length) probeFiles(c.id, true); return; }
  settleSent(u, sent.topic);
}
async function openWork() {
  const name = $("#nw-name").value.trim(), scope = $("#nw-scope").value.trim(), stream = $("#nw-stream").checked, keeper = $("#nw-keeper").value;
  if (!oneLine(name)) { $("#nw-name").focus(); toast("Give it a name of one line"); return; }
  if (!oneLine(scope)) { $("#nw-scope").focus(); toast("Say in one line what belongs in it"); return; }
  if (stream && !keeper) { $("#nw-keeper").focus(); toast("Pick a keeper"); return; }
  const go = j => { if (j) navigate(`w/${j.slug || slugOf(name)}`, null); return j; };
  if (!stream) { go(await send("works", { name, scope, stream: false }, "Opened")); return; }
  openSheet(`<h3 id="sheet-title">Open the standing channel ${esc(name)}?</h3><p>A standing channel takes its threads out of your lists unless one needs you, and is never removed. ${esc(nameOf(keeper))} keeps it.</p>`,
    async () => go(await send("works", { name, scope, stream: true, keeper }, "Standing channel opened", true)), "Open standing channel");
}

/* ---------- events ---------- */
/* A pasted image (or file) is attached; text pasted with it, as some apps send, is pasted as text and the file left. */
document.addEventListener("paste", e => {
  const ta = e.target, cd = e.clipboardData;
  if (!ta || ta.id !== "reply-text" || !cd || !cd.files || !cd.files.length) return;
  if (cd.getData && cd.getData("text/plain")) return;
  e.preventDefault();
  attachFiles(ta.dataset.draft, cd.files);
});
/* Typing @ (or # in a new thread) opens the panel at once: boxInput. */
document.addEventListener("input", e => {
  if (e.target && e.target.id === "sq") { searchInput(e.target.value); return; }
  const ta = e.target, k = ta.dataset && ta.dataset.draft;
  if (!k) return;
  if (ta.id === "reply-text") boxInput(ta, e.data, e.inputType); else draft.set(k, ta.value);
});
document.addEventListener("change", e => {
  if (e.target.dataset && e.target.dataset.pushset !== undefined) { pushSwitch(); return; }
  if (e.target.id === "attach-input") { const fs = Array.from(e.target.files || []); e.target.value = ""; attachFiles(composerCtx().id, fs); return; }
  if (e.target.dataset && e.target.dataset.stream !== undefined) {
    const s = e.target.checked;
    $("#nw-keeper-field").hidden = !s; $("#nw-keeper").disabled = !s;
    $("#nw-send").textContent = s ? "Open standing channel" : "Open";
    $("#nw-title").textContent = s ? "New standing channel" : "New channel";
    const l = $("#nw-line"); l.hidden = !s; l.textContent = s ? STREAM_LINE : "";
  }
});
document.addEventListener("click", async e => {
  const b = e.target.closest("button, a");
  if (!b) {   // an entry's root text, not on a link: opens the thread, unless the press selected text
    const w = e.target.closest(".ew");
    if (w && !(window.getSelection && String(window.getSelection()))) navigate(state.view, { kind: "topic", id: w.dataset.entry });
    return;
  }
  const d = b.dataset;
  if (d.fold !== undefined) { toggleFold(b); return; }
  if (d.blockedAll !== undefined) {
    state.blockedAll = !state.blockedAll;
    renderPane();
    const c = $("[data-blocked-all]"); if (c) c.focus({ preventScroll: true });
    return;
  }
  if (d.go !== undefined) {
    if (d.go === "new-work" || d.go === "new-stream") { navigate(state.view, { kind: "new", id: d.go === "new-work" ? "work" : "stream" }); return; }
    const m = d.go.match(/^(.*)\/new\/thread$/);
    if (m) { navigate(m[1], { kind: "new", id: "thread" }); return; }
    // From 900px the open thread stays open while another place is picked (Amendment 2026-12-06 (10), "Moving about").
    // System draws no thread: the thread is kept in the address and opens again, by itself if it was, when the owner picks another place.
    const o = state.open, keep = wide() && o && o.kind === "topic" ? { kind: "topic", id: o.id } : null;
    if (d.go === "system") { navigate("system", keep, state.solo); return; }
    const back = keep || (state.view === "system" && state.kept ? state.kept.open : null);
    navigate(d.go, back, keep ? state.solo : !!(state.view === "system" && state.kept && state.kept.solo)); return;
  }
  if (d.back !== undefined || d.closethread !== undefined) { navigate(state.view, null); return; }
  if (d.solo !== undefined) { replaceRoute(routeOf(state.view, state.open, !state.solo)); return; }
  if (d.goquote !== undefined) { goToQuote(d.goquote); return; }
  if (d.newest !== undefined) { toNewest(); return; }
  if (d.ext && FIXTURES) { e.preventDefault(); toast(`Opens ${d.ext} on GitHub`); return; }
  if (d.jump) { e.preventDefault(); const p = $(`#${d.jump}`); if (p) p.scrollIntoView({ block: "start" }); return; }
  if (d.post && b.getAttribute("href").startsWith("#post-")) { e.preventDefault(); const p = $(`#post-${d.post}`) || $(`[data-answer="${d.post}"]`); if (p) { p.scrollIntoView({ block: "center" }); } return; }
  if (d.open) { navigate(state.view, { kind: d.open, id: d.id, ...(d.open === "s" && d.event != null ? { event: Number(d.event) } : {}) }); return; }
  if (d.sessSignin !== undefined) { try { await signIn(); } catch (err) { toast(`Could not sign in: ${err.message}`); return; } refresh(); if (state.view === "search") runSearch(); return; }
  if (d.mute) { const m = d.muted === "true"; if ($("#sheet").open) $("#sheet").close(); await send(`topics/${d.mute}/mute`, { muted: !m }, m ? "Unmuted" : "Muted"); return; }
  if (d.done) { await done(d.done); return; }
  if (d.more) { moreSheet(d.more); return; }
  if (d.chanmore) { chanSheet(d.chanmore); return; }
  if (d.hide) { const to = d.hideTo === "true"; if ($("#sheet").open) $("#sheet").close(); await send(`works/${encodeURIComponent(d.hide)}/hidden`, { hidden: to }, to ? "Hidden" : "In the sidebar"); return; }
  if (d.rowmenu) { rowSheet(d.rowmenu); return; }
  if (d.rename) { renameSheet(d.rename); return; }
  if (d.move) { moveSheet(d.move); return; }
  if (d.people) { peopleSheet(d.people); return; }
  if (d.place !== undefined) { if ($("#sheet").open) $("#sheet").close(); return; }   // the link goes on to the place
  if (d.unfold) {
    const id = Number(d.unfold);
    if (state.unfolded.has(id)) state.unfolded.delete(id); else state.unfolded.add(id);
    renderOpen(false);
    const c = $(`[data-unfold="${id}"]`); if (c) c.focus({ preventScroll: true });
    return;
  }
  if (d.everyone) { state.everyone.add(Number(d.everyone)); renderOpen(false); return; }
  if (d.sum) {
    const t = data[`topics/${d.sum}`], id = Number(d.sum);
    if (state.shown.has(id)) state.shown.delete(id);
    else {
      state.shown.add(id);
      if (!t || !t.summary || t.summary.upto !== t.last_id) send(`topics/${d.sum}/summary`, {}, "Summarising");
    }
    if ($("#sheet").open) $("#sheet").close();
    renderOpen(false); return;
  }
  if (d.ask) {
    // The quote and @<role> go in front of an unfinished draft; they do not replace it (startNew).
    state.ask = { role: d.ask, quote: `> ${d.asked}\n\n` }; state.continues = null;
    startNew();
    if (state.open && state.open.kind === "new" && state.open.id !== "work") renderOpen(true);
    navigate(state.view, { kind: "new", id: "thread" }); return;
  }
  if (d.continue) {
    if ($("#sheet").open) $("#sheet").close();
    const t = data[`topics/${d.continue}`];
    state.continues = t ? { id: t.id, title: t.title, work: t.work } : { id: Number(d.continue), title: "", work: null };
    navigate(state.view, { kind: "new", id: "thread" }); return;
  }
  if (d.fulltitle !== undefined) { showFull(state.full !== openTopicId()); return; }
  if (d.quote) { const q = d.quote === "sheet" ? sheetQuote : quoting; if ($("#sheet").open) $("#sheet").close(); closeMenu(false); quoteInto(q); return; }
  if (d.replyto) { if ($("#sheet").open) $("#sheet").close(); closeMenu(false); state.sel = Number(d.replyto); renderOpen(false); syncComposer(); const ta = $("#reply-text"); if (ta) ta.focus(); return; }
  if (d.copy) { if ($("#sheet").open) $("#sheet").close(); closeMenu(true); copyPost(Number(d.copy)); return; }
  if (d.copylink) { if ($("#sheet").open) $("#sheet").close(); closeMenu(true); copyLink(Number(d.copylink)); return; }
  if (d.pmenu) { if (state.menu && state.menu.pid === d.pmenu) closeMenu(true); else openMenu(d.pmenu); return; }
  if (d.sel) { const id = Number(d.sel); state.sel = state.sel === id ? null : id; renderOpen(false); syncComposer(); const ta = $("#reply-text"); if (ta && state.sel != null) ta.focus(); return; }
  if (d.unsel !== undefined) { state.sel = null; renderOpen(false); syncComposer(); return; }
  if (d.pick) { const on = state.pick && state.pick.key === d.pick; state.pick = on ? null : { post: Number(d.q), key: d.pick }; renderOpen(false); syncComposer(); return; }
  if (d.tag) { pickRow({ kind: "tag", name: d.tag }); return; }
  if (d.cc) { pickRow({ kind: "cc", name: d.cc }); return; }
  if (d.chan !== undefined) { pickRow(d.chan ? { kind: "work", name: d.chan } : { kind: "general", name: "general" }); return; }
  if (d.send) { await sendComposer(b); return; }
  if (d.attach !== undefined) { const i = $("#attach-input"); if (i) i.click(); return; }
  if (d.unfile || d.unup) { removeFile(composerCtx().id, d); return; }
  if (d.openWork !== undefined) { await openWork(); return; }
  if (d.goticket !== undefined) { await goTicket(); return; }
  if (d.action === "pause") { if (!b.disabled) pauseSheet(); return; }
  if (d.action === "resume") {   // one press: a 409 confirm, not a sheet, asks when it matters
    if (!b.disabled) await send("actions/resume", {}, "Yard resumed", true);
    return;
  }
  if (d.retract) { retractSheet(d.retract); return; }
  if (d.permAllow) { if (!b.disabled) { b.disabled = true; await send(`permissions/${encodeURIComponent(d.permAllow)}`, { answer: "allow" }, "Allowed"); b.disabled = false; } return; }
  if (d.permDeny) { denySheet(d.permDeny); return; }
  if (d.permAll) {   // Show all: the whole input, from its own read; the thread carries the first 2,000 bytes
    const name = `permissions/${d.permAll}`;
    if (!data[name]) await load(name);
    if (!data[name]) { toast(`Could not load the whole command: ${errors[name] || "no answer"}`); return; }
    renderOpen(false); return;
  }
  if (d.confirmAnswer) { confirmAnswerSheet(d.confirmAnswer); return; }
  if (d.endAnswer) { endAnswerSheet(d.endAnswer); return; }
  if (d.picture) { if (d.picture === "sheet") pictureSheet(); else await pictureWrite(d.picture); return; }
  if (d.setting) { settingSheet(d.setting); return; }
  if (d.setClear) {
    const why = setWhy();
    if (!why) { $("#set-why").focus(); toast("Say why you are going back to the default"); return; }
    if (await send("settings", { key: d.setClear, clear: true, why }, `${d.setClear}: the default is back`) !== false || FIXTURES) $("#sheet").close();
    return;
  }
  if (d.pkRename) {
    const label = ($("#pk-label").value || "").replace(/\s+/g, " ").trim();
    if (!label) { $("#pk-label").focus(); toast("Give the passkey a name"); return; }
    await send(`passkeys/${d.pkRename}`, { label }, "Renamed");
    return;
  }
  if (d.pkRemove) {
    if (b.disabled) return;
    openSheet(`<h3 id="sheet-title">Remove this passkey?</h3><p>The device that holds it can no longer sign in to Yard, and its sessions end now. You can add it again later with a new code.</p>`,
      async () => { const sent = await send(`passkeys/${d.pkRemove}`, { remove: true }, "Removed"); if (sent) navigate("settings", null); return sent; }, "Remove", true);
    return;
  }
  if (d.push) { await pushAct(b); return; }
  if (d.action) { sheetForAction(d.action, d.lane); return; }
  if (d.chatOlder) { if (!b.disabled) { b.disabled = true; await loadChatOlder(d.chatOlder); b.disabled = false; } return; }
  if (d.unreadStep !== undefined) { stepNewReplies(); return; }
  if (d.whole) {   // Show more: the root's whole text, from the thread's own read; Show less cuts it again
    const id = String(d.whole);
    if (wholeRoots.has(id)) wholeRoots.delete(id);
    else {
      if (!data[`topics/${id}`]) await load(`topics/${id}`);
      if (!data[`topics/${id}`]) { toast(`Could not load the thread: ${errors[`topics/${id}`] || "no answer"}`); return; }
      wholeRoots.add(id);
    }
    render(); if (!state.open) renderPane();
    return;
  }
  if (d.listOlder) {
    if (b.disabled) return;
    b.disabled = true;
    const ok = await loadListOlder(d.listOlder);
    b.disabled = false;
    if (ok) render();
    return;
  }
  if (d.older) {
    if (b.disabled) return;
    b.disabled = true;
    const ok = await loadOlder(d.older);
    b.disabled = false;
    if (ok) renderOpen(false);
    return;
  }
  if (d.unpark) {
    const t = data[`topics/${d.unpark}`];
    if (!t || t.state !== "open") { toast("Already closed"); return; }
    let confirm = false;
    const ruling = !!d.ruling;   // a send-back: the note is the ruling, and needed
    openSheet(`<h3 id="sheet-title">${ruling ? "Send back" : "Unpark"} ${esc(t.ticket)}</h3><p class="q">${esc(t.title)}</p><p>${ruling ? "It runs again with your ruling, to make the change without editing the workflow." : "The ticket runs again from where it parked."}</p>
      <div class="field"><label for="unpark-note">${ruling ? "Ruling" : `Note <span class="note">Optional.</span>`}</label>
      <textarea id="unpark-note" rows="3" placeholder="What the next run should know"></textarea></div><div id="unpark-confirm"></div>`,
      async () => {
        const note = $("#unpark-note").value.trim(), body = note ? { note, topic: t.id } : { topic: t.id };
        if (confirm) body.confirm = true;
        const sent = await send(`tickets/${encodeURIComponent(t.ticket)}/unpark`, body, `${t.ticket} may run again`, true, true);
        if (sent && sent.confirm) {
          confirm = true;
          $("#unpark-confirm").innerHTML = `<p><strong>Unpark anyway?</strong></p><ul>${sent.confirm.map(x => `<li>${esc(x)}</li>`).join("")}</ul>`;
          $('#sheet [data-sheet="ok"]').textContent = "Unpark anyway";
          return false;
        }
        return sent;
      }, ruling ? "Send back" : "Unpark", false,
      () => { const ta = $("#unpark-note"); if (!ruling || ta.value.trim()) return true; ta.focus(); toast("Give the ruling first"); return false; });
    return;
  }
  if (d.parkmove) {
    const t = data[`topics/${d.parkmove}`];
    if (!t || t.state !== "open") { toast("Already closed"); return; }
    if (!data.roles) await load("roles");
    if (!data.roles) { toast("Could not load roles"); return; }
    const takers = data.roles.roles.map(r => r.name).filter(n => n !== OWNER && n !== t.to);
    openSheet(`<h3 id="sheet-title">Hand ${esc(t.ticket)} to a role</h3><p class="q">${esc(t.title)}</p><p>The stop and this thread go to the role you pick, with your reason.</p>
      ${picker(takers.map(n => [n, ""]))}
      <div class="field"><label for="park-why">Why</label><textarea id="park-why" rows="3" placeholder="What the role should decide"></textarea></div>`,
      to => send(`tickets/${encodeURIComponent(t.ticket)}/park-move`, { to, why: $("#park-why").value.trim(), topic: t.id }, `Park moved to ${to}`, true),
      "Move it", false,
      () => { const ta = $("#park-why"); if (ta.value.trim()) return true; ta.focus(); toast("Say why first"); return false; });
    return;
  }
  if (d.sheet) {
    const s = $("#sheet");
    if (d.sheet === "ok") {
      if (s._check && !s._check()) return;
      const pick = s.querySelector('input[name="pick"]:checked');
      if (s._busy) return;
      s._busy = true; b.disabled = true;
      let sent;
      try { sent = await s._ok(pick && pick.value); } finally { s._busy = false; b.disabled = false; }
      if (sent !== false || FIXTURES) s.close();
    } else s.close();
  }
});

/* ---------- swipes and long presses on a row (under 900px) ----------
   Right uncovers Mute or Unmute and a full swipe does it. A press held
   still for half a second opens both as a sheet. A mostly vertical move is a scroll and does nothing here. */
const SWIPE = { slop: 10, show: 60, full: 0.6, hold: 500, open: 96 };
/* What a swipe of dx pixels on a row width px wide does when the finger lifts. */
function swipeEnd(dx, width) {
  if (dx >= SWIPE.full * width) return "mute";
  if (dx >= SWIPE.show) return "show-mute";
  return null;
}
let gesture = null;
const slide = (row, x) => { for (const t of [row.querySelector(".ew") || row.querySelector(".t"), row.querySelector(".showmore")]) if (t) t.style.transform = x ? `translateX(${x}px)` : ""; };
function unswipe(except) {
  for (const r of document.querySelectorAll(".trow[data-swiped]")) if (r !== except) { delete r.dataset.swiped; slide(r, 0); }
}
/* A post under 900px has no Reply control: a press held still on it opens its menu (postSheet). A move is a scroll, or a
   wide table or code line scrolling inside the post, and opens nothing. A press on a link or a control is left to it. */
function postPress(e) {
  const post = e.target.closest && e.target.closest("#posts .post");
  if (!post || wide() || e.touches.length !== 1 || e.target.closest("a, button, summary, input, textarea")) return null;
  const p = e.touches[0], g = { post: post.dataset.pid, x: p.clientX, y: p.clientY, axis: null, held: false };
  g.timer = setTimeout(() => { if (gesture === g && !g.axis) g.held = postSheet(g.post); }, SWIPE.hold);
  return g;
}
document.addEventListener("touchstart", e => {
  const row = e.target.closest && e.target.closest(".trow");
  unswipe(row);
  if (!row) { gesture = postPress(e); return; }
  if (!row || wide() || e.touches.length !== 1 || (e.target.closest(".sw") && row.dataset.swiped)) { gesture = null; return; }
  const p = e.touches[0], id = row.dataset.row;
  gesture = { row, id, x: p.clientX, y: p.clientY, dx: 0, axis: null, held: false, was: row.dataset.swiped };
  const g = gesture;
  g.timer = setTimeout(() => { if (gesture === g && !g.axis) { g.held = true; rowSheet(id); } }, SWIPE.hold);
});
document.addEventListener("touchmove", e => {
  const g = gesture;
  if (!g || g.held) return;
  const p = e.touches[0], dx = p.clientX - g.x, dy = p.clientY - g.y;
  if (!g.axis && Math.max(Math.abs(dx), Math.abs(dy)) > SWIPE.slop) { g.axis = Math.abs(dx) > Math.abs(dy) ? "x" : "y"; clearTimeout(g.timer); }
  if (g.post) return;   // a post scrolls; it does not swipe
  if (g.axis !== "x") return;
  const t = rowTopic(g.id);
  if (!t || t.state !== "open") return;
  e.preventDefault();
  g.dx = Math.max(0, dx + (g.row.dataset.swiped === "mute" ? SWIPE.open : 0));
  slide(g.row, g.dx);
}, { passive: false });   // a sideways swipe must not also scroll the page
document.addEventListener("touchend", e => {
  const g = gesture;
  gesture = null;
  if (!g) return;
  clearTimeout(g.timer);
  if (g.held) { e.preventDefault(); return; }   // the sheet is open: the lifted finger must not open the thread too
  if (g.post) return;
  if (g.axis !== "x") {   // a tap on an uncovered row covers it again and opens nothing
    if (!g.axis && g.was) { e.preventDefault(); delete g.row.dataset.swiped; slide(g.row, 0); }
    return;
  }
  e.preventDefault();
  const t = rowTopic(g.id), act = t && t.state === "open" ? swipeEnd(g.dx, g.row.offsetWidth || 390) : null;
  delete g.row.dataset.swiped; slide(g.row, 0);
  if (act === "mute") send(`topics/${g.id}/mute`, { muted: !t.muted }, t.muted ? "Unmuted" : "Muted");
  else if (act) { g.row.dataset.swiped = act.slice(5); slide(g.row, SWIPE.open); }
}, { passive: false });
document.addEventListener("touchcancel", () => {   // an interrupted swipe leaves the row as it stood before it
  const g = gesture;
  gesture = null;
  if (!g) return;
  clearTimeout(g.timer);
  if (g.post) return;
  const w = g.row.dataset.swiped;
  slide(g.row, w === "mute" ? SWIPE.open : 0);
});

/* ---------- keys ----------
   What a key press does, or null. While a text field has focus only Esc and Enter in a composer do anything, so typing and
   dictation reach the field unchanged. Enter sends and Shift+Enter makes a new line; Enter while an input method composes
   does neither; on a touch keyboard Enter makes a new line and the Send button sends. */
const KEYS = [["j or ↓", "Next thread"], ["k or ↑", "Previous thread"], ["Enter", "Open the thread; in a composer, send"], ["Shift + Enter", "New line"],
  ["@, or # in a new thread", "Name a role, or a channel: ↑ and ↓ mark a row, Enter picks it"], ["Esc", "Close a panel, menu or sheet, or the open thread"], ["g then n, g, s", "Inbox, General, System"], ["g then t", "Open a ticket by its number"], ["⌘K or Ctrl + K", "Search sessions"], ["r", "Write in the open thread"], ["Menu key or Shift + F10", "On a post: its menu, Reply, Copy text and Copy link; with text selected in it, Quote"], ["Q, R, ⌘C or Ctrl + C", "In a post's menu: Quote, Reply, Copy text"], ["?", "This list"]];
const G_VIEWS = { n: "inbox", g: "general", s: "system" };
function keyAction(e, { typing, composer, sheet, g, touch: coarse, post, panel, ticketBox, searchBox }) {
  if (e.key === "Enter" && ticketBox) return e.isComposing || e.keyCode === 229 ? null : "goticket";
  // With the panel open, the box's Enter picks the marked row and the arrows move the mark.
  if (panel && typing && composer && !e.isComposing && e.keyCode !== 229 && !e.shiftKey) {
    if (e.key === "Enter" && !e.ctrlKey && !e.metaKey) return "panelpick";
    if (e.key === "ArrowDown") return "panelnext";
    if (e.key === "ArrowUp") return "panelprev";
  }
  // The menu key, or Shift+F10, on a focused post opens its menu, at every width.
  if (post && !sheet && (e.key === "ContextMenu" || (e.key === "F10" && e.shiftKey && !e.ctrlKey && !e.altKey && !e.metaKey))) return "postmenu";
  if (e.key === "Enter") {
    if (!typing || !composer || e.shiftKey || e.isComposing || e.keyCode === 229 || coarse) return null;
    return "send";
  }
  if (e.key === "Escape") return sheet ? null : "clear";   // the dialog closes itself on Esc
  if ((e.metaKey || e.ctrlKey) && !e.altKey && !e.shiftKey && (e.key === "k" || e.key === "K")) return sheet ? null : "search";
  if (searchBox && e.key === "ArrowDown") return "next";   // from the search box down to its rows
  if (typing || sheet || e.metaKey || e.ctrlKey || e.altKey) return null;
  if (g && G_VIEWS[e.key]) return `view:${G_VIEWS[e.key]}`;
  if (g && e.key === "t") return "ticket";
  return { j: "next", ArrowDown: "next", k: "prev", ArrowUp: "prev", g: "g", r: post ? null : "reply", "?": "help" }[e.key] || null;
}
const isField = el => !!el && (el.tagName === "TEXTAREA" || el.tagName === "SELECT" || (el.tagName === "INPUT" && !["radio", "checkbox", "button"].includes(el.type)) || el.isContentEditable);
/* The id of the post that has focus itself, or null: a control inside a post keeps its own keys. */
const focusedPost = a => a && a.dataset && a.dataset.pid && a.classList && a.classList.contains("post") ? a.dataset.pid : null;
/* From 900px a right click anywhere on a post opens its menu at the pointer, in place of the browser's; with text of the
   post selected the menu offers Quote. The menu key also sends a contextmenu event to the focused post: its menu is
   already open, under ⋯, and stays there. Under 900px only that event is taken: it opens the post's sheet. */
document.addEventListener("contextmenu", e => {
  const el = elOf(e.target), post = el && el.closest && el.closest("#posts .post");
  if (wide()) {
    if (!post || !postIn(post.dataset.pid) || el.closest("input, textarea, select")) return;
    const m = state.menu;
    if (m && m.pid === String(post.dataset.pid) && Date.now() - m.keyed < 600) { e.preventDefault(); return; }
    if (openMenu(post.dataset.pid, { x: e.clientX, y: e.clientY })) e.preventDefault();
    return;
  }
  if (focusedPost(e.target) && e.target === document.activeElement && postIn(e.target.dataset.pid)) { e.preventDefault(); postSheet(e.target.dataset.pid); }
});
let gAt = 0;
document.addEventListener("keydown", e => {
  const a = document.activeElement;
  // The marks open the member list on Enter and Space: the page presses them itself, so the key is one the page can test.
  if ((e.key === "Enter" || e.key === " ") && a && a.matches && a.matches("button[data-people]") && !e.repeat) { e.preventDefault(); peopleSheet(a.dataset.people); return; }
  if (state.menu) { menuKey(e); return; }   // an open post's menu takes every key (D-389-1)
  if (a && a.classList && a.classList.contains("handle") && handleKey(a, e)) return;
  const post = focusedPost(a);
  const act = keyAction(e, { typing: isField(a), composer: !!a && a.id === "reply-text", sheet: $("#sheet").open || $("#signin").open, g: Date.now() - gAt < 1500, touch: touch(), post: !!post, panel: !!state.panel, ticketBox: !!a && a.id === "gt-num", searchBox: !!a && a.id === "sq" });
  gAt = 0;
  if (!act) return;
  if (act === "postmenu") { if (wide() ? openMenu(post, null, true) : postSheet(post)) e.preventDefault(); return; }
  if (act === "g") { gAt = Date.now(); return; }
  if (act.startsWith("panel")) { e.preventDefault(); panelKey(act); return; }
  if (act === "send") { e.preventDefault(); const b = $("#thread [data-send]"); if (b) b.click(); return; }
  if (act === "goticket") { e.preventDefault(); goTicket(); return; }
  if (act === "ticket") { e.preventDefault(); ticketBox(); return; }
  if (act === "search") { e.preventDefault(); openSearch(); return; }
  if (act === "clear") {
    if (state.full != null) { showFull(false); return; }
    if (state.panel) { state.panel = null; syncComposer(); return; }
    if (state.open) navigate(state.view, null);
    else if (state.view === "search") navigate(search.from, null);   // Escape closes search, back where it was opened
    return;
  }
  if (act.startsWith("view:")) { navigate(act.slice(5), null); return; }
  if (act === "next" || act === "prev") {
    if (state.open && !wide()) return;   // the phone's thread covers the list: arrows scroll it
    const rows = listRows(), cur = rows.indexOf(document.activeElement);
    const i = step(rows.length, cur >= 0 ? cur : rows.findIndex(b => b.getAttribute("aria-current") === "true"), act === "next" ? 1 : -1);
    if (i < 0) return;
    e.preventDefault(); rows[i].focus(); rows[i].scrollIntoView({ block: "nearest" });
    return;
  }
  if (act === "reply") { const ta = $("#reply-text"); if (ta) { e.preventDefault(); ta.focus(); } return; }
  if (act === "help") {
    $("#sheet-body").innerHTML = `<h3 id="sheet-title">Keys</h3><dl class="kv keys">${KEYS.map(([k, v]) => `<dt><kbd>${esc(k)}</kbd></dt><dd>${esc(v)}</dd>`).join("")}</dl>
      <p class="note">Keys do nothing while you type, except Esc and Enter.</p>
      <div class="acts"><button type="button" class="new" data-sheet="cancel">Close</button></div>`;
    $("#sheet").showModal();
  }
});

render();
renderFoot();
applyRoute(parseRoute(location.hash));
refresh();
