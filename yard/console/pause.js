"use strict";
/* The break-glass pause (console-api.md, The page's end): for when the app cannot be used and launching must stop.
   Served by yardd at /pause. With no session the page holds only #signin, which signs in with the passkey and reloads,
   as the file viewer does. Signed in, it shows launching's state in one line from GET /api/system, Pause with an
   optional one-line reason and Resume. Both are one-use writes (identities.md section 4): each takes a challenge for
   its method, path and body, signed by the passkey when yardd asks for the assertion. A resume yardd answers 409
   confirm lists why; it is sent again with "confirm": true only once the owner has read that and said yes.
   Under the state line it shows the outage line of GET /api/status, as yardd gives it, once a minute: hidden when
   there is none or that read fails. */
const $ = s => document.querySelector(s);
const REASON_MAX = 200;   // bytes, as POST /api/actions/pause takes it
const REFRESH_MS = 5000;  // how often the open page reads the state again
const OUTAGE_MS = 60000; // how often it reads the outage line again
const why =(j, r) => j.detail || j.error || `HTTP ${r.status}`;
async function postJSON(path, body, headers = {}) {
  const r = await fetch(path, { method: "POST", headers: { "Content-Type": "application/json", Accept: "application/json", ...headers }, body: typeof body === "string" ? body : JSON.stringify(body) });
  return [r, await r.json().catch(() => ({}))];
}
async function passkey(publicKey) {
  if (typeof PublicKeyCredential === "undefined" || !PublicKeyCredential.parseRequestOptionsFromJSON) throw new Error("this browser has no passkeys here: open Yard over https");
  return (await navigator.credentials.get({ publicKey: PublicKeyCredential.parseRequestOptionsFromJSON(publicKey) })).toJSON();
}

/* "14:05" today, "28 Nov 14:05" another day, in the device's time zone. */
const MONTH = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
function when(ms, now = Date.now()) {
  const d = new Date(ms), n = new Date(now), two = x => String(x).padStart(2, "0");
  const hm = `${two(d.getHours())}:${two(d.getMinutes())}`;
  const today = d.getFullYear() === n.getFullYear() && d.getMonth() === n.getMonth() && d.getDate() === n.getDate();
  return today ? hm : `${d.getDate()} ${MONTH[d.getMonth()]} ${hm}`;
}
/* Launching's state in one line, from the system read's `launching`. */
function stateLine(l, now = Date.now()) {
  if (l.on) return "Running";
  const who = l.paused_by === "owner" ? "you" : l.paused_by === "red-main" ? "a red main branch" : (l.paused_by || "someone");
  return `Paused by ${who}${l.since != null ? ` since ${when(l.since, now)}` : ""}${l.reason ? `: ${l.reason}` : ""}`;
}

async function load() {
  try {
    const r = await fetch("/api/system", { headers: { Accept: "application/json" } });
    const j = await r.json().catch(() => ({}));
    if (!r.ok || !j.launching) throw new Error(why(j, r));
    $("#state").textContent = stateLine(j.launching);
    $("#pause").hidden = $("#why").hidden = !j.launching.on;
    $("#resume").hidden = j.launching.on;
  } catch (e) { $("#state").textContent = `Could not read Yard: ${e.message}`; }
}

/* The outage line (identities.md section 3, "Sleep and restarts"), as yardd's text gives it. */
async function outage() {
  let text = null;
  try {
    const r = await fetch("/api/status", { headers: { Accept: "application/json" } });
    const j = await r.json().catch(() => ({}));
    text = r.ok && j.outage ? j.outage.text : null;
  } catch (e) { text = null; }
  $("#outage").textContent = text || "";
  $("#outage").hidden = !text;
}

/* Sends one press; true when yardd took it. */
async function press(action, body) {
  const path = `/api/actions/${action}`;
  for (;;) {
    const text = JSON.stringify(body);
    let [r, j] = await postJSON("/auth/challenge", { method: "POST", path, body: text });
    if (r.status === 401) { say("Not sent: you are not signed in. Reload this page to sign in."); return false; }
    if (!r.ok) { say(`Not sent: ${why(j, r)}`); return false; }
    const headers = j.assertion === true ? { "X-Yard-Assertion": btoa(JSON.stringify(await passkey(j.publicKey))) } : { "X-Yard-Challenge": j.id };
    try { [r, j] = await postJSON(path, text, headers); }
    catch (e) {
      // The press may have reached yardd and committed with only the answer lost: the outcome is unknown, so read it.
      say(`Unknown whether it was sent (${e.message}): the state line shows what yardd has now.`);
      await load();
      return false;
    }
    if (r.status === 409 && j.error === "confirm" && !body.confirm) {
      if (!confirm(`${[].concat(j.detail || []).join("\n")}\n\nResume anyway?`)) { say("Not resumed."); return false; }
      body = { ...body, confirm: true };
      continue;
    }
    if (r.status === 401 && j.error === "sign_in") { say("Not sent: you are not signed in. Reload this page to sign in."); return false; }
    if (!r.ok || !j.ok) { say(`Not sent: ${why(j, r)}`); return false; }
    say(j.text || "Done");
    return true;
  }
}
const say = text => { $("#status").textContent = text; };
/* One button at a time, so a second tap does not send a second press. */
async function run(button, action, body) {
  button.disabled = true;
  try { if (await press(action, body)) await load(); }
  catch (e) { say(`Not sent: ${e.message}`); }
  finally { button.disabled = false; }
}

const signin = $("#signin");
if (signin) {
  signin.addEventListener("click", async () => {
    signin.disabled = true;
    say("Waiting for the passkey…");
    try {
      let [r, j] = await postJSON("/auth/login/options", {});
      if (!r.ok) throw new Error(why(j, r));
      [r, j] = await postJSON("/auth/login", { credential: await passkey(j.publicKey) });
      if (!r.ok) throw new Error(why(j, r));
      location.reload();
    } catch (e) { say(`Not signed in: ${e.message}`); signin.disabled = false; }
  });
} else {
  $("#pause").addEventListener("click", () => {
    const reason = $("#reason").value.trim();
    if (new TextEncoder().encode(reason).length > REASON_MAX) { say(`Not sent: at most ${REASON_MAX} bytes`); return; }
    run($("#pause"), "pause", reason ? { reason } : {});
  });
  $("#resume").addEventListener("click", () => run($("#resume"), "resume", {}));
  // Launching can be paused or resumed elsewhere while this page is open: read it again, so the state is never stale.
  load();
  setInterval(() => { if (!$("#pause").disabled && !$("#resume").disabled) load(); }, REFRESH_MS);
  outage();
  setInterval(outage, OUTAGE_MS);
}
