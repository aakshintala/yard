"use strict";
/* For the browser tests only; the console never serves this file. dumpDom runs one headless Chrome to dump one page.
   On a host running many checks at once, a launch sometimes dies before it loads the page, for
   reasons that are Chrome's and not the page's (t-533): its teardown watchdog fires ("Teardown watchdog expired"),
   or dyld cannot load the framework from the per-launch code_sign_clone copy of the app ("Library not loaded").
   dumpDom retries such a launch, up to `tries` launches in all, and rejects on any other failure, a timeout, or the
   last failed launch, so a crash the page causes still fails the test. launchDevtools does the same for a Chrome
   started with --remote-debugging-port. browser.test.js starts one such Chrome for its whole run (t-685): openPage
   gives each page a browser context of its own, and dumpPage loads a harness page there and ends it as soon as the
   page writes its result. */
const fs = require("node:fs");
const path = require("node:path");
const { execFile, spawn } = require("node:child_process");
const { devtoolsPort } = require("./ready_file.js");

const LAUNCH_FAILURE = /Teardown watchdog expired|Library not loaded: .*Google Chrome Framework|Trying to load the allocator multiple times/;
const launchFailed = e => !e.killed && e.code !== "ETIMEDOUT" && e.code !== "ABORT_ERR" && LAUNCH_FAILURE.test(String(e.stderr || ""));

function dumpDom(chrome, args, options, tries = 3, log = console.log) {
  return new Promise((resolve, reject) => {
    const attempt = n => execFile(chrome, args, options, (e, out, err) => {
      if (!e) return resolve(out);
      e.stderr = err;
      if (n < tries && launchFailed(e)) {
        const line = String(err).trim().split("\n").filter(l => LAUNCH_FAILURE.test(l))[0];
        log(`browser.test.js: Chrome failed to launch (launch ${n} of ${tries}), retrying: ${line}`);
        return attempt(n + 1);
      }
      reject(e);
    });
    attempt(1);
  });
}

// Resolves to what `promise` resolves to, or to `fallback` after `ms`; the timer is cleared once the race is decided,
// so it neither keeps the process up after the wait nor lets it end early.
const within = (promise, ms, fallback) => {
  let timer;
  return Promise.race([promise, new Promise(r => { timer = setTimeout(r, ms, fallback); })]).finally(() => clearTimeout(timer));
};
// Chrome starts in a process group of its own, so a signal to the group reaches the helpers it started too.
const signalGroup = (proc, sig) => { try { process.kill(-proc.pid, sig); } catch {} };
/* Stops `proc` and its group, and resolves once `proc` has exited: SIGTERM, then SIGKILL if it is still there after
   `graceMs`. SIGKILL cannot be ignored, so the wait for its exit has no limit. */
async function stop(proc, exited, graceMs) {
  signalGroup(proc, "SIGTERM");
  if (await within(exited.then(() => true), graceMs, false)) return;
  signalGroup(proc, "SIGKILL");
  await exited;
}

/* Starts Chrome with `args`, which name `profile` as its --user-data-dir, and resolves to { proc, port, stop } once it
   writes its DevTools port. A launch that exits first with a launch failure on stderr is retried; any other exit, or
   no port in time, rejects, after Chrome has exited. The caller awaits `stop()` when it is done. Options: `tries`
   launches in all, `log`, `portMs` to wait for the port, `graceMs` between SIGTERM and SIGKILL, and `signal`, which
   ends the wait for the port early the way the timeout does. `probe(port)`, when given, must resolve once Chrome serves
   a page: Chrome that exits with a launch failure after it wrote its port, before the probe resolves, is retried too
   (t-685).
   A Chrome that stays up and writes no port in `portMs` (seen on CI runners under load, t-993) is stopped and started
   once more, in a fresh profile dir beside `profile` that replaces it in the --user-data-dir argument; `stop()`, or the
   failure, removes that dir. When that second start fails too, the error has `infra` set and names both tries: Chrome
   did not start, which is the host's fault and not the page's. */
function launchDevtools(chrome, args, profile, { tries = 3, log = console.log, portMs = 20000, graceMs = 2000, signal, probe } = {}) {
  let first = null, fresh = null;   // the first try's failure, and the profile dir made for the second
  const cleanup = () => { if (fresh) fs.rmSync(fresh, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 }); };
  const attempt = async n => {
    try { return await launch(n); } catch (e) {
      if (!first) throw e;
      cleanup();
      const infra = new Error(`Chrome never started: first try: ${first.message}; second try, in a fresh profile dir: ${e.message}`);
      infra.infra = true;
      throw infra;
    }
  };
  const launch = async n => {
    fs.rmSync(path.join(profile, "DevToolsActivePort"), { force: true });
    const proc = spawn(chrome, args, { stdio: ["ignore", "ignore", "pipe"], detached: true });
    let err = "";
    proc.stderr.on("data", d => { if (err.length < 1 << 16) err += d; });
    const exited = new Promise(r => proc.once("exit", (code, sig) => r({ code, signal: sig })));
    // The wait for the port ends when Chrome exits first, so it does not poll on after a retry or a failure.
    const waiting = new AbortController();
    if (signal) signal.aborted ? waiting.abort() : signal.addEventListener("abort", () => waiting.abort(), { once: true });
    let got = await Promise.race([devtoolsPort(profile, portMs, waiting.signal).then(port => ({ port }), error => ({ error })), exited.then(exit => ({ exit }))]);
    waiting.abort();
    if (got.port && probe) {
      const served = await Promise.race([probe(got.port).then(() => true, () => false), exited.then(exit => ({ exit }))]);
      if (served === false) {   // the probe failed: Chrome is either on its way out or not serving
        const exit = await within(exited, 1000, null);
        if (!exit) { await stop(proc, exited, graceMs); throw new Error("Chrome wrote its DevTools port but did not serve a page"); }
        got = { exit };
      } else if (served !== true) got = served;
    }
    if (got.port) return { proc, port: got.port, stop: async () => { await stop(proc, exited, graceMs); cleanup(); } };
    if (got.error) {
      // No port in time: stop Chrome and wait for it to go, so no process outlives the caller's profile cleanup.
      await stop(proc, exited, graceMs);
      if (first || (signal && signal.aborted)) throw got.error;
      first = got.error;
      // Only a dir the arguments name can be swapped; with none, Chrome starts again in `profile`.
      const old = `--user-data-dir=${profile}`;
      if (args.includes(old)) {
        fresh = fs.mkdtempSync(profile.replace(/\/+$/, "") + "-retry-");
        args = args.map(a => a === old ? `--user-data-dir=${fresh}` : a);
        profile = fresh;
      }
      log(`browser.test.js: Chrome wrote no DevTools port in ${portMs} ms, starting it once more in a fresh profile dir: ${got.error.message}`);
      return launch(n);
    }
    // Let stderr drain after the exit, without waiting on a helper that may hold it open.
    await within(new Promise(r => proc.once("close", r)), 1000);
    const e = new Error(`Chrome exited (code ${got.exit.code}, signal ${got.exit.signal}) before its DevTools port: ${err.trim().slice(-2000)}`);
    e.stderr = err;
    if (n < tries && launchFailed(e)) {
      log(`browser.test.js: Chrome failed to launch (launch ${n} of ${tries}), retrying: ${err.split("\n").filter(l => LAUNCH_FAILURE.test(l))[0]}`);
      return launch(n + 1);
    }
    throw e;
  };
  return attempt(1);
}

/* A DevTools socket: send(method, params) resolves to the command's result and rejects on its error; on(event, cb)
   hears an event. */
async function connect(url) {
  const ws = new WebSocket(url), waiting = new Map(), heard = new Map();
  let n = 0;
  await new Promise((res, rej) => { ws.onopen = res; ws.onerror = () => rej(new Error("DevTools socket failed: " + url)); });
  ws.onmessage = ev => {
    const m = JSON.parse(ev.data);
    if (m.id && waiting.has(m.id)) { const [res, rej] = waiting.get(m.id); waiting.delete(m.id); m.error ? rej(new Error(JSON.stringify(m.error))) : res(m.result); }
    else if (m.method) for (const cb of heard.get(m.method) || []) cb(m.params);
  };
  ws.onclose = () => { for (const [, rej] of waiting.values()) rej(new Error("DevTools socket closed")); waiting.clear(); };
  return {
    send: (method, params = {}) => new Promise((res, rej) => { const id = ++n; waiting.set(id, [res, rej]); ws.send(JSON.stringify({ id, method, params })); }),
    on: (method, cb) => heard.set(method, [...(heard.get(method) || []), cb]),
    close: () => ws.close(),
  };
}

/* A blank page in a new browser context of the Chrome on `port`, so it shares no storage, cache or service worker with
   another page. Resolves to { url, close }: `url` is the
   page's DevTools socket, and close() disposes of the context and its pages. */
async function openPage(port) {
  const browser = await connect((await (await fetch(`http://127.0.0.1:${port}/json/version`)).json()).webSocketDebuggerUrl);
  try {
    const { browserContextId } = await browser.send("Target.createBrowserContext");
    const { targetId } = await browser.send("Target.createTarget", { url: "about:blank", browserContextId });
    return { url: `ws://127.0.0.1:${port}/devtools/page/${targetId}`,
      close: async () => { try { await browser.send("Target.disposeBrowserContext", { browserContextId }); } finally { browser.close(); } } };
  } catch (e) { browser.close(); throw e; }
}

/* Loads `url` in a new page under virtual time, as --virtual-time-budget does, and resolves to its DOM, as --dump-dom
   prints it, once the top page's #result holds text or `budget` ms of virtual time have run out, whichever comes
   first. The page serializes itself the moment #result is written, before any timer of its own can change it. The
   viewport is the one --dump-dom gave (a new headless window's varies). `media` is emulated media features, such as
   [{ name: "prefers-reduced-motion", value: "reduce" }]. Rejects when neither comes within `ms` real ms. */
const RESULT = "__yardResult", DOM = `(document.doctype ? new XMLSerializer().serializeToString(document.doctype) : "") + document.documentElement.outerHTML`;
/* The page reports its DOM the moment text is first written to the top page's #result: through the textContent setter,
   so a write that a second one follows in the same task is still seen as the first, and through a MutationObserver for
   any other way of writing it. */
const WATCH = `(() => { if (window !== top) return; let sent = false;
  const send = () => { const r = document.getElementById("result"); if (!sent && r && r.textContent) { sent = true; ${RESULT}(${DOM}); } };
  const d = Object.getOwnPropertyDescriptor(Node.prototype, "textContent");
  Object.defineProperty(Node.prototype, "textContent", { ...d, set(v) { d.set.call(this, v); if (this.id === "result") send(); } });
  new MutationObserver(send).observe(document, { childList: true, subtree: true, characterData: true }); })()`;
async function dumpPage(port, url, { budget, media = [], ms }) {
  const page = await openPage(port);
  let tab;
  try {
    tab = await connect(page.url);
    const ended = new Promise(r => { tab.on("Runtime.bindingCalled", e => r(e.payload)); tab.on("Emulation.virtualTimeBudgetExpired", () => r(null)); });
    await tab.send("Page.enable");   // without it, the script below does not run in the page
    await tab.send("Runtime.enable");
    await tab.send("Runtime.addBinding", { name: RESULT });
    await tab.send("Page.addScriptToEvaluateOnNewDocument", { source: WATCH });
    await tab.send("Emulation.setDeviceMetricsOverride", { width: 780, height: 380, deviceScaleFactor: 1, mobile: false });
    if (media.length) await tab.send("Emulation.setEmulatedMedia", { features: media });
    // Virtual time holds still until the navigation has begun: on the blank page before it, nothing is pending and the
    // whole budget would run out at once.
    await tab.send("Emulation.setVirtualTimePolicy", { policy: "pause" });
    await tab.send("Page.navigate", { url });
    await tab.send("Emulation.setVirtualTimePolicy", { policy: "pauseIfNetworkFetchesPending", budget });
    const dom = await within(ended, ms, undefined);
    if (dom === undefined) throw new Error(`${url}: no result and the budget not spent after ${ms / 1000}s`);
    return dom !== null ? dom : (await tab.send("Runtime.evaluate", { expression: DOM, returnByValue: true })).result.value;
  } finally { if (tab) tab.close(); await page.close(); }
}

/* The line browser.test.js prints for a failed run: INFRA when Chrome never started on either try (the host's fault),
   FAIL for a page's (t-993). */
const failureLine = e => `${e && e.infra ? "INFRA" : "FAIL"} headless Chrome: ${e && e.message}`;

module.exports = { failureLine, dumpDom, launchDevtools, launchFailed, openPage, dumpPage };
