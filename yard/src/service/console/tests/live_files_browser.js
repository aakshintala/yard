"use strict";
/* Run by `a_page_given_figures_can_send_them_nowhere` with
   node <this> <chrome> <console base> <session> <work dir> [<browser flag>...].
   It prints the port of its STUN server, which the files need, and is then told the files on its standard input,
   comma-separated, each id:way, where way is `stay` (the file tries everything that leaves it in its frame) `leave` (its last step is a navigation)
   or `unsealed` (the viewer must refuse it figures, so it tries nothing).
   Every host but the console resolves to one local server, "outside", that records each connection and each byte; STUN
   servers beside it record each packet. A control page, not sealed, reaches both first, so an empty record means
   something. Each file logs what it was handed and each try, read here from the browser; a `leave` file is done when
   the viewer says the file left its frame. After the last file, one more visit of the control page comes in behind
   anything still on its way.
   Then prints one JSON line: {"files": [[<each line a file logged>]], "said": [<the viewer's line>], "outside": [<what came>]}. */
const dgram = require("node:dgram");
const http = require("node:http");
const path = require("node:path");

const [chrome, base, session, work, ...flags] = process.argv.slice(2);
const sleep = ms => new Promise(r => setTimeout(r, ms));
// Exits only once `what` is out: process.exit drops what a full stderr pipe has not taken yet, and a failed Chrome start
// says a lot (t-3538). Await it: it never resolves, so nothing runs on meanwhile.
const failed = what => new Promise(() => process.stderr.write(`live_files_browser.js: ${what}\n`, () => process.exit(1)));

(async () => {
  let phase = "control", outside = [];
  // The control page has a server of its own: a call goes on sending to it for a while after its page is gone.
  const stunServer = async seen => {
    const socket = dgram.createSocket("udp4");
    socket.on("message", seen);
    await new Promise(r => socket.bind(0, "127.0.0.1", r));
    return socket.address().port;
  };
  let controls = 0;
  const controlStun = await stunServer(() => controls++);
  const stun = await stunServer(() => outside.push(phase + " packet"));
  const rtc = `(() => { const c = new RTCPeerConnection({ iceServers: [{ urls: "stun:127.0.0.1:${controlStun}" }] });
    c.createDataChannel("x"); c.createOffer().then(o => c.setLocalDescription(o)); })();`;
  const server = http.createServer((req, res) => {
    outside.push(`${phase} ${req.url}`);
    res.writeHead(200, { "content-type": "text/html" }).end(`<link rel="icon" href="data:,"><script>${rtc}</script>`);
  });
  server.on("connection", c => {
    outside.push(phase + " connection");
    c.on("error", () => {});
  });
  await new Promise(r => server.listen(0, "127.0.0.1", r));

  process.stdout.write(stun + "\n");
  let files = "";
  for await (const part of process.stdin) files += part;

  // Leave room for both 20-second starts as well as the browser checks.
  setTimeout(() => failed("timed out"), 120000);
  const { browser, port } = await require(path.join(__dirname, "chrome_start.js")).startChrome(chrome,
    ["--headless=new", "--disable-gpu", "--no-sandbox", "--no-first-run", "--no-default-browser-check", "--use-mock-keychain",
      "--remote-debugging-port=0", "--ignore-certificate-errors", "--no-pings",
      `--host-resolver-rules=MAP cdnjs.cloudflare.com 127.0.0.1:${server.address().port}, MAP far.example 127.0.0.1:${server.address().port}`, ...flags, "about:blank"], work);
  process.on("exit", () => browser.kill("SIGKILL"));
  const pages = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
  const ws = new WebSocket(pages.find(p => p.type === "page").webSocketDebuggerUrl);
  await new Promise(r => ws.addEventListener("open", r));
  let next = 0, logged = [];
  const waiting = new Map();
  const send = (method, params = {}, sessionId) => new Promise(r => {
    waiting.set(++next, r);
    ws.send(JSON.stringify({ id: next, method, params, sessionId }));
  });
  ws.addEventListener("message", e => {
    const m = JSON.parse(e.data);
    if (waiting.has(m.id)) { waiting.get(m.id)(m); waiting.delete(m.id); }
    // Full Chrome runs the sealed frame in a process of its own, with a session of its own.
    if (m.method === "Target.attachedToTarget") {
      send("Runtime.enable", {}, m.params.sessionId);
      send("Runtime.runIfWaitingForDebugger", {}, m.params.sessionId);
    }
    if (m.method === "Runtime.consoleAPICalled") {
      const [mark, text] = m.params.args.map(a => a.value);
      if (mark === "probe") logged.push(text);
    }
  });
  const until = async (what, done) => {
    for (let i = 0; i < 200; i++) { if (await done()) return; await sleep(50); }
    await failed(`${what}: ${JSON.stringify({ phase, logged, outside })}`);
  };
  const line = async () => {
    const r = await send("Runtime.evaluate", { expression: "document.querySelector('#figures')?.textContent" });
    return r.result?.result?.value || "";
  };
  const control = async name => {
    controls = 0;
    await send("Page.navigate", { url: `http://far.example/${name}` });
    await until(`${name} was not seen`, () => outside.includes(`${phase} /${name}`) && controls > 0);
  };

  await send("Page.enable");
  await send("Runtime.enable");
  await send("Target.setAutoAttach", { autoAttach: true, waitForDebuggerOnStart: true, flatten: true });
  await control("control");
  await send("Page.navigate", { url: "about:blank" });
  server.closeAllConnections();
  await sleep(300);
  outside = [];
  const cookie = await send("Network.setCookie", { name: "yard_session", value: session, url: base, httpOnly: true, sameSite: "Strict" });
  if (!cookie.result?.success) await failed("the session cookie was not set");

  const seen = { files: [], said: [] };
  for (const file of files.trim().split(",")) {
    const [id, way] = file.split(":");
    phase = "file " + seen.files.length;
    logged = [];
    await send("Page.navigate", { url: `${base}/files/${id}` });
    if (way === "unsealed") {
      await until("the file was not shown without figures", async () => logged.includes("shown") && (await line()).startsWith("No live figures"));
      // Long enough for the figures to be read and handed over, were they.
      await sleep(1000);
    } else await until("the file never finished its tries", () => logged.includes("done"));
    if (way === "leave") await until("the file never left its frame", async () => (await line()).includes("left its frame"));
    seen.files.push(logged);
    seen.said.push(await line());
  }
  phase = "after";
  await control("after");
  seen.outside = outside.filter(what => !what.startsWith("after "));
  process.stdout.write(JSON.stringify(seen) + "\n", () => process.exit(0));
})().catch(e => failed(e.stack));
