"use strict";
/* The viewer around an HTML file with live figures: it reads the results of the queries the file names, hands them
   into the sealed frame, and tells their state here, outside what the file can draw on. It takes no message from the
   frame, and hands nothing over once the frame has loaded a second time, which the file's own document never does.
   Before the file is loaded, a probe of yardd's own shows whether this browser follows the seal: in one that does not,
   the file is shown and no figures are read. */
const id = location.pathname.split("/").pop();
const line = document.querySelector("#figures");
let results = null, loads = 0, timer = 0, reading = false, sealed = false;
const time = at => new Date(at).toLocaleTimeString();
const left = () => loads > 1;
function hand() {
  // Before its first load the frame has no listener yet; that load hands them over.
  if (!results || loads !== 1) return;
  document.querySelector("#file").contentWindow.postMessage({ type: "yard-figures", filled_at: results.filled_at, queries: results.queries }, "*");
}
function told(page) {
  if (left()) return "This file left its frame, so it is given no more figures. Reload to read it again.";
  if (!page.role_configured) return `No live figures: ${page.role} is not a role here.`;
  const said = [results ? `${page.role}'s figures from ${time(results.filled_at)}.` : page.failure ? "No figures." : "Reading figures…"];
  if (page.failure) said.push(`The last read failed: ${page.failure}.`);
  for (const [name, query] of Object.entries(results ? results.queries : {})) {
    if (query.error) said.push(`${name} failed: ${query.error}${query.columns ? ` (showing its figures from ${time(query.figures_at)})` : ""}.`);
  }
  return said.join(" ");
}
/* Read again when the next figures may be there, and only while the page is in view: a page nobody reads costs nothing. */
async function read() {
  clearTimeout(timer);
  if (!sealed || document.hidden || reading || left()) return;
  reading = true;
  let wait = 60;
  try {
    const r = await fetch(`/api/files/${id}/figures`, { headers: { Accept: "application/json" }, cache: "no-store" });
    const page = await r.json().catch(() => ({}));
    if (!r.ok) throw new Error(r.status === 401 ? "sign in again: reload this page" : page.detail || page.error || `HTTP ${r.status}`);
    // Figures dropped here to save memory stay on the page until newer ones come.
    if (page.results) results = page.results;
    line.textContent = told(page);
    hand();
    if (page.filling) wait = 1;
    else if (page.refresh_secs) wait = page.refresh_secs;
  } catch (err) {
    line.textContent = `${results ? `Figures from ${time(results.filled_at)}. ` : ""}Not read: ${err.message}.`;
  }
  reading = false;
  timer = setTimeout(read, wait * 1000);
}
/* Caught on its way down, and told from the frame's empty start and the probe by its address. */
document.addEventListener("load", e => {
  if (e.target.tagName !== "IFRAME" || !e.target.id || !e.target.hasAttribute("src")) return;
  loads += 1;
  if (left() && sealed) line.textContent = told({});
  else hand();
}, true);
document.addEventListener("visibilitychange", read);
const sleep = ms => new Promise(r => setTimeout(r, ms));
/* Settles once a call made here, under no seal, has found its own addresses: the probe's would have by then. */
const called = () => new Promise((done, failed) => {
  if (!window.RTCPeerConnection) return done();
  const call = new RTCPeerConnection();
  call.onicegatheringstatechange = () => { if (call.iceGatheringState === "complete") { call.close(); done(); } };
  call.createDataChannel("x");
  call.createOffer().then(offer => call.setLocalDescription(offer)).catch(failed);
});
/* The ways out this browser leaves open to a sealed frame. Silence is not a seal: it throws unless the same request and
   the same call work from this page. */
async function ways() {
  const frame = Object.assign(document.createElement("iframe"), { src: "/live_probe", hidden: true });
  frame.setAttribute("sandbox", "allow-scripts");
  let call = false;
  const tried = new Promise(done => addEventListener("message", e => {
    if (e.source !== frame.contentWindow) return;
    if (e.data.call) call = true;
    else done(e.data.open);
  }));
  document.body.append(frame);
  try {
    const open = await tried;
    if (!(await fetch("/live_probe", { cache: "no-store" })).ok) throw new Error("the probe was not served");
    await called();
    await sleep(500);
    return call ? [...open, "a call"] : open;
  } finally { frame.remove(); }
}
/* The file loads only once the probe is gone, so it can neither slow the probe nor answer for it. */
async function start() {
  let why;
  try {
    const open = await Promise.race([ways(), sleep(10000).then(() => { throw new Error("the probe did not answer"); })]);
    if (!open.length) sealed = true;
    else why = `this browser would let the file send them out, by ${open.join(", ")}. A current Chrome does not`;
  } catch (err) { why = `whether this browser seals the file could not be told: ${err.message}. Reload to try again`; }
  if (!sealed) line.textContent = `No live figures: ${why}.`;
  const frame = document.querySelector("#file");
  frame.src = frame.dataset.src;
  read();
}
addEventListener("DOMContentLoaded", start);
