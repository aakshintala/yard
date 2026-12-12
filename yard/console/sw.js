"use strict";
/* The console's service worker (console-api.md, Amendment 2026-12-05 (9), ticket 37).
   Every push it receives shows a notification: a browser withdraws a subscription whose pushes are handled silently, so
   whatever holds a notification back is decided in yardd, never here. yardd's payload is {role, title, thread}
   (D-287-1): the role's name is the notification's title, the thread's title its body, and the thread's id its tag, so a
   newer notification for a thread replaces the older, and its link, so a press opens the thread. A push it cannot
   read still shows one, saying only that something came. */
const FALLBACK = { title: "Yard", body: "Something new in Yard", tag: undefined, url: "./#needs" };
const nameOf = n => n === "yardd" || n === "yard" ? "Yard" : n[0].toUpperCase() + n.slice(1);
function notice(data) {
  let j;
  try { j = data ? data.json() : null; } catch { j = null; }
  if (!j || typeof j !== "object" || typeof j.role !== "string" || !j.role || typeof j.title !== "string") return FALLBACK;
  const thread = Number.isSafeInteger(j.thread) && j.thread > 0 ? j.thread : null;
  return {
    title: nameOf(j.role),
    body: j.title,
    tag: thread == null ? undefined : `thread-${thread}`,
    url: thread == null ? "./#needs" : `./#needs/topic/${thread}`,
  };
}
self.addEventListener("install", () => self.skipWaiting());
self.addEventListener("activate", e => e.waitUntil(self.clients.claim()));
self.addEventListener("push", e => {
  const n = notice(e.data);
  const opts = { body: n.body, data: { url: n.url } };
  if (n.tag) { opts.tag = n.tag; opts.renotify = true; }
  e.waitUntil(self.registration.showNotification(n.title, opts));
});
/* A press opens the thread: in a console already open, which shows it at once, else in a new one. */
self.addEventListener("notificationclick", e => {
  e.notification.close();
  const url = new URL((e.notification.data && e.notification.data.url) || "./#needs", self.registration.scope);
  e.waitUntil((async () => {
    const open = await self.clients.matchAll({ type: "window", includeUncontrolled: true });
    // Only the console page itself takes the message: /enrol and a file viewer share the origin but do not listen.
    const home = new URL(self.registration.scope).pathname;
    const here = open.find(c => { const u = new URL(c.url); return u.origin === url.origin && (u.pathname === home || u.pathname === home + "index.html"); });
    if (here) {
      here.postMessage({ open: url.hash });
      if (here.focus) await here.focus();
      return;
    }
    await self.clients.openWindow(url.href);
  })());
});
