"use strict";
/* Console 43's browser test, run by `an_html_file_runs_in_the_viewer_and_reaches_nothing` with
   node <this> <chrome> <console base> <session> <file ids, comma-separated> <work dir>.
   It opens the viewer for each HTML file in turn in headless Chrome, signed in, with two hosts mapped to local servers:
   - cdnjs.cloudflare.com, a listed script host (the default), served over https with a throwaway certificate;
   - far.example, an unlisted host, whose server records every connection, whatever is sent on it.
   Each file (in the Rust test) reports what it could do by loading a script from the listed host, then tries to
   leave one way: by the top window's address, a link, or its frame's address. A blocked navigation can leave the
   frame on an error page, so each way has a file of its own. This prints one JSON line:
   {"reports": [<what each file saw>], "far": [<what reached far.example>], "bare": [<connections that carried nothing>]}. */
const fs = require("node:fs");
const http = require("node:http");
const https = require("node:https");
const path = require("node:path");
const { execFileSync, spawn } = require("node:child_process");

const [chrome, base, session, ids, work] = process.argv.slice(2);
const sleep = ms => new Promise(r => setTimeout(r, ms));
const listen = server => new Promise(r => server.listen(0, "127.0.0.1", () => r(server.address().port)));

(async () => {
  const far = [];
  let phase = "control";
  const farServer = http.createServer((req, res) => { far.push(phase + " " + req.url); res.writeHead(200).end("far"); });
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
  const listed = https.createServer({ key: fs.readFileSync(key), cert: fs.readFileSync(cert) }, (req, res) => {
    const url = new URL(req.url, "https://x");
    if (url.pathname === "/report.js") reports.push(JSON.parse(decodeURIComponent(url.search.slice(1))));
    res.writeHead(200, { "content-type": "text/javascript" }).end(url.pathname === "/listed.js" ? "window.listedLoaded = 1;" : "");
  });
  const listedPort = await listen(listed);

  const profile = path.join(work, "profile");
  const browser = spawn(chrome, ["--headless=new", "--disable-gpu", "--no-sandbox", "--no-first-run", "--no-default-browser-check",
    `--user-data-dir=${profile}`, "--remote-debugging-port=0", "--ignore-certificate-errors", "--no-pings",
    `--host-resolver-rules=MAP cdnjs.cloudflare.com 127.0.0.1:${listedPort}, MAP far.example 127.0.0.1:${farPort}`, "about:blank"],
    { stdio: "ignore" });
  const done = code => { browser.kill("SIGKILL"); farServer.close(); listed.close(); process.exit(code); };
  setTimeout(() => { console.error("files_browser.js: timed out"); done(1); }, 90000);

  let port = null;
  for (let i = 0; i < 200 && !port; i++) {
    try { port = fs.readFileSync(path.join(profile, "DevToolsActivePort"), "utf8").split("\n")[0]; } catch { await sleep(100); }
  }
  const pages = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
  const ws = new WebSocket(pages.find(p => p.type === "page").webSocketDebuggerUrl);
  await new Promise(r => ws.addEventListener("open", r));
  let next = 0;
  const waiting = new Map();
  ws.addEventListener("message", e => {
    const m = JSON.parse(e.data);
    if (waiting.has(m.id)) { waiting.get(m.id)(m); waiting.delete(m.id); }
  });
  const send = (method, params = {}) => new Promise(r => { const n = ++next; waiting.set(n, r); ws.send(JSON.stringify({ id: n, method, params })); });

  // Control: a page that goes to far.example is seen, so an empty record below means something.
  await send("Page.navigate", { url: "http://far.example/control" });
  const controlled = () => far.some(seen => seen.endsWith(" /control"));
  for (let i = 0; i < 50 && !controlled(); i++) await sleep(100);
  if (!controlled()) { console.error("files_browser.js: the control never reached far.example"); done(1); }
  await send("Page.navigate", { url: "about:blank" });
  await sleep(300);
  phase = "blank";
  far.length = 0;
  bare.length = 0;

  const cookie = await send("Network.setCookie", { name: "yard_session", value: session, url: base, httpOnly: true, sameSite: "Strict" });
  if (!cookie.result || !cookie.result.success) { console.error("files_browser.js: the session cookie was not set"); done(1); }
  for (const [n, id] of ids.split(",").entries()) {
    phase = "file " + n;
    await send("Page.navigate", { url: `${base}/files/${id}` });
    for (let i = 0; i < 150 && reports.length <= n; i++) await sleep(100);
    // The file tries to leave after it reports.
    await sleep(2000);
  }
  process.stdout.write(JSON.stringify({ reports, far, bare }) + "\n");
  done(0);
})().catch(e => { console.error(e); process.exit(1); });
