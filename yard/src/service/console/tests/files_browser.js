"use strict";
/* Console 43's browser test, run by `an_html_file_runs_in_the_viewer_and_reaches_nothing` with
   node <this> <chrome> <console base> <session> <files, comma-separated, each id:way> <work dir>,
   where way is `top` (the file leaves by the top window's address, which the sandbox refuses before any request) or
   `frame` (it leaves by its own frame, which the viewer's frame-src blocks and the browser logs).
   It opens the viewer for each HTML file in turn in headless Chrome, signed in, with two hosts mapped to local servers:
   - cdnjs.cloudflare.com, a listed script host (the default), served over https with a throwaway certificate;
   - far.example, an unlisted host, whose server records every connection, whatever is sent on it.
   Each file (in the Rust test) reports what it could do by loading a script from the listed host, then tries to
   leave one way: by the top window's address, a link, or its frame's address. A blocked navigation can leave the
   frame on an error page, so each way has a file of its own. Nothing here waits a fixed time for an escape: a `top`
   file sends `attempted.js` to the listed host right after it made its attempt, and the run goes on only when that
   arrived; a `frame` file goes on only when the browser logged the viewer's frame-src refusing its navigation to
   far.example. A `frame` file's `attempted.js` is not waited for: its blocked navigation swaps the frame's document
   for an error page, and on a loaded host that can land before the request leaves, which drops it (t-749). The
   refusal is logged only once the attempt, the file's last step, was made. A file that never gets there fails the run. This prints one JSON line:
   {"reports": [<what each file saw>], "far": [<what reached far.example>], "bare": [<connections that carried nothing>]}. */
const fs = require("node:fs");
const http = require("node:http");
const https = require("node:https");
const path = require("node:path");
const { execFileSync } = require("node:child_process");

const [chrome, base, session, files, work] = process.argv.slice(2);
const sleep = ms => new Promise(r => setTimeout(r, ms));
const listen = server => new Promise(r => server.listen(0, "127.0.0.1", () => r(server.address().port)));

(async () => {
  const far = [];
  let phase = "control";
  const farServer = http.createServer((req, res) => { far.push(phase + " " + req.url); res.writeHead(200, { "content-type": "text/html" }).end('<link rel="icon" href="data:,">far'); });
  // Any bytes on a connection count, a request or not. A connection that carries none is kept apart: Chrome opens one
  // speculatively when a frame's navigation starts, before the viewer's frame-src stops it, and sends nothing on it.
  const bare = [];
  farServer.on("connection", c => {
    const at = phase;
    bare.push(at);
    c.once("data", d => { bare.splice(bare.indexOf(at), 1); far.push(at + " bytes " + d.subarray(0, 8).toString()); });
  });
  const farPort = await listen(farServer);

  const key = path.join(work, "key.pem"), cert = path.join(work, "cert.pem");
  execFileSync("openssl", ["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", key, "-out", cert, "-days", "1",
    "-subj", "/CN=cdnjs.cloudflare.com"], { stdio: "ignore" });
  const reports = [];
  const attempted = [];
  const listed = https.createServer({ key: fs.readFileSync(key), cert: fs.readFileSync(cert) }, (req, res) => {
    const url = new URL(req.url, "https://x");
    if (url.pathname === "/report.js") reports.push(JSON.parse(decodeURIComponent(url.search.slice(1))));
    if (url.pathname === "/attempted.js") attempted.push(phase);
    res.writeHead(200, { "content-type": "text/javascript" }).end(url.pathname === "/listed.js" ? "window.listedLoaded = 1;" : "");
  });
  const listedPort = await listen(listed);

  // The Rust test starts this with a HOME of its own and no Keychain in it; --use-mock-keychain keeps Chrome from
  // waiting on the login Keychain to store the session cookie, where it hung until the timeout (t-428).
  let browser;
  const finish = code => { if (browser) browser.kill("SIGKILL"); farServer.close(); listed.close(); process.exit(code); };
  setTimeout(() => { console.error("files_browser.js: timed out"); finish(1); }, 90000);
  const started = await require(path.join(__dirname, "chrome_start.js")).startChrome(chrome,
    ["--headless=new", "--disable-gpu", "--no-sandbox", "--no-first-run", "--no-default-browser-check", "--use-mock-keychain",
      "--remote-debugging-port=0", "--ignore-certificate-errors", "--no-pings",
      `--host-resolver-rules=MAP cdnjs.cloudflare.com 127.0.0.1:${listedPort}, MAP far.example 127.0.0.1:${farPort}`, "about:blank"], work);
  browser = started.browser;
  const port = started.port;
  const pages = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
  const ws = new WebSocket(pages.find(p => p.type === "page").webSocketDebuggerUrl);
  await new Promise(r => ws.addEventListener("open", r));
  let next = 0;
  const waiting = new Map();
  const listeners = [];
  ws.addEventListener("message", e => {
    const m = JSON.parse(e.data);
    if (waiting.has(m.id)) { waiting.get(m.id)(m); waiting.delete(m.id); }
    else if (m.method) listeners.slice().forEach(listener => listener(m));
  });
  // The next browser event named `method` that `matches`: ask for it before the step that causes it.
  const event = (method, matches = () => true) => new Promise(r => {
    const listener = m => {
      if (m.method === method && matches(m.params)) { listeners.splice(listeners.indexOf(listener), 1); r(m.params); }
    };
    listeners.push(listener);
  });
  // The browser's own refusals of a frame's navigation to far.example by the viewer's frame-src, per phase: the one
  // message that says this navigation was stopped, not one of the file's other blocked loads; and any frame that lands
  // on far.example. A started navigation is not a reach: chrome-headless-shell reports one before the viewer's frame-src refuses it, and the frame
  // then lands on an error page. Full Chrome runs the sandboxed frame in a process of its own, so this page's session
  // sees none of its events; there the far.example server's record alone shows whether the frame got out.
  const framesBlocked = [];
  listeners.push(m => {
    if (m.method === "Log.entryAdded" && /^Framing 'http:\/\/far\.example\/[^']*' violates the following Content Security Policy directive: "frame-src/.test(m.params.entry.text)) framesBlocked.push(phase);
    if (m.method === "Page.frameNavigated" && m.params.frame.url.includes("far.example")) far.push(phase + " landed " + m.params.frame.url);
  });
  // Wait for `done()` to be true, as the browser makes it so; a run that never gets there fails.
  const until = async (what, done) => {
    for (let i = 0; i < 150 && !done(); i++) await sleep(100);
    if (!done()) { console.error("files_browser.js: " + what); finish(1); }
  };
  const send = (method, params = {}) => new Promise(r => { const n = ++next; waiting.set(n, r); ws.send(JSON.stringify({ id: n, method, params })); });

  await send("Page.enable");
  await send("Log.enable");
  // Control: a page that goes to far.example is seen, so an empty record below means something.
  const controlLoaded = event("Page.loadEventFired");
  await send("Page.navigate", { url: "http://far.example/control" });
  await controlLoaded;
  await until("the control never reached far.example", () => far.some(seen => seen.endsWith(" /control")));
  const blank = event("Page.frameNavigated", params => params.frame.url === "about:blank");
  await send("Page.navigate", { url: "about:blank" });
  await blank;
  phase = "blank";
  far.length = 0;
  bare.length = 0;

  const cookie = await send("Network.setCookie", { name: "yard_session", value: session, url: base, httpOnly: true, sameSite: "Strict" });
  if (!cookie.result || !cookie.result.success) { console.error("files_browser.js: the session cookie was not set"); finish(1); }
  for (const [n, file] of files.split(",").entries()) {
    const [id, way] = file.split(":");
    phase = "file " + n;
    await send("Page.navigate", { url: `${base}/files/${id}` });
    await until(`file ${n} never reported`, () => reports.length > n);
    // The file tries to leave after it reports. A `top` file says so once it has tried; a `frame` file's word can be
    // lost to its own blocked navigation, so the browser's refusal of that navigation stands for it (t-749).
    if (way === "frame") await until(`the browser never blocked file ${n}'s frame`, () => framesBlocked.includes(phase));
    else await until(`file ${n} never finished its attempts`, () => attempted.includes(phase));
  }
  // Killing the browser drops the reports it has not sent yet, so stay up until the Rust test has read them
  // (it writes `release` then), or for a minute at most.
  for (let i = 0; i < 600 && !fs.existsSync(path.join(work, "release")); i++) await sleep(100);
  process.stdout.write(JSON.stringify({ reports, far, bare }) + "\n");
  finish(0);
// Exit only once the error is out: process.exit drops what a full stderr pipe has not taken yet, and a failed Chrome
// start says a lot (t-3538).
})().catch(e => { console.error(e); process.stderr.write("", () => process.exit(1)); });
