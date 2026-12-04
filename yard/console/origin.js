"use strict";
/* Passkeys work only at the console's own origin ([console] origin). A page opened on localhost or a loopback
   address while that origin names another host says so and links there (console-api.md, Secure context). */
const LOOPBACK = /^(localhost|127(\.\d{1,3}){3}|\[::1\])$/;
/* The URL to send the reader to, or null when this page is already where passkeys work. */
function elsewhere(page, origin) {
  if (!origin) return null;
  const here = new URL(page), there = new URL(origin);
  if (!LOOPBACK.test(here.hostname) || LOOPBACK.test(there.hostname)) return null;
  return new URL(here.pathname + here.search + here.hash, there).href;
}
/* The console's origin, once read. Asks that overlap share one read, so a late failure cannot hide an earlier
   success. A failed read is not remembered: the next ask reads again. */
let known, reading;
function consoleOrigin() {
  if (known !== undefined) return Promise.resolve(known);
  return reading || (reading = (async () => {
    try {
      const r = await fetch(new URL("auth/origin", location.href), { headers: { Accept: "application/json" } });
      if (!r.ok) return null;
      known = (await r.json()).origin || null;
      return known;
    } finally { reading = undefined; }
  })());
}
/* The URL to send the reader to, worked out from the page as it is now (the view and topic open at this moment),
   or null: this page works as it did, or the origin is not known yet. */
async function originTarget() {
  try { return elsewhere(location.href, await consoleOrigin()); } catch (e) { return null; }
}
function showNotice(tries) {
  originTarget().then(target => {
    // a read that failed is tried again for as long as the page is open, backing off from 5 s to a minute
    if (!target) { if (known === undefined) setTimeout(() => showNotice(tries + 1), Math.min(5000 * 2 ** tries, 60000)); return; }
    const notice = document.querySelector("#origin-notice"), link = document.createElement("a");
    link.href = target;
    link.textContent = new URL(target).origin;
    notice.textContent = "Passkeys work only at the console's own address: ";
    notice.append(link);
    notice.hidden = false;
  });
}
showNotice(0);
