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
/* The URL to send the reader to, resolved once: the notice and the sign-in sheet both use it. */
const originTarget = (async () => {
  try {
    const r = await fetch(new URL("auth/origin", location.href), { headers: { Accept: "application/json" } });
    return r.ok ? elsewhere(location.href, (await r.json()).origin) : null;
  } catch (e) { return null; }   // No notice: the page works as it did.
})();
originTarget.then(target => {
  if (!target) return;
  const notice = document.querySelector("#origin-notice"), link = document.createElement("a");
  link.href = target;
  link.textContent = new URL(target).origin;
  notice.textContent = "Passkeys work only at the console's own address: ";
  notice.append(link);
  notice.hidden = false;
});
