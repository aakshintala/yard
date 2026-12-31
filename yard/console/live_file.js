"use strict";
/* The viewer around an HTML file with live figures: it reads the results of the queries the file names, hands them
   into the sealed frame, and tells their state here, outside what the file can draw on. It takes no message from the
   frame, and hands nothing over once the frame has loaded a second time, which the file's own document never does. */
const id = location.pathname.split("/").pop();
const line = document.querySelector("#figures");
let results = null, loads = 0, timer = 0, reading = false;
const time = at => new Date(at).toLocaleTimeString();
const left = () => loads > 1;
function hand() {
  // Before its first load the frame has no listener yet; that load hands them over.
  if (!results || loads !== 1) return;
  document.querySelector("iframe").contentWindow.postMessage({ type: "yard-figures", filled_at: results.filled_at, queries: results.queries }, "*");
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
  if (document.hidden || reading || left()) return;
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
/* Caught on its way down: this script runs before the frame is parsed, so no load of it is missed. */
document.addEventListener("load", e => {
  if (e.target.tagName !== "IFRAME") return;
  loads += 1;
  if (left()) line.textContent = told({});
  else hand();
}, true);
document.addEventListener("visibilitychange", read);
read();
