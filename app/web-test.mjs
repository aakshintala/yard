#!/usr/bin/env node
// Opens the web bundle `build-web.sh` made in headless Chromium, waits for the sample Home to draw,
// and fails on a panic or any error in the browser's console. Usage: node web-test.mjs DIR_OR_URL.
// CHROME names the browser when none of the usual commands is on PATH. No packages: it talks to the
// browser's DevTools protocol itself.
import { spawn, spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { extname, join, resolve, sep } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";

// The sidebar and General channel come from separate showcase reads. The channel draws each
// thread's opening text, not its title, so that opening text proves General's read landed.
const HOME = ["Orchard", "Each channel starts with one ticket now. This room holds the news for all three."];
const DRAW_MS = 60_000;
const TYPES = { ".html": "text/html", ".js": "text/javascript", ".wasm": "application/wasm" };

const input = process.argv[2];
if (!input) throw new Error("usage: node web-test.mjs DIR_OR_URL");
const remote = /^https?:\/\//.test(input);
const root = remote ? null : resolve(input);

// The console's private test data must not ship in the public showcase bundle.
if (root && readFileSync(join(root, "app_bg.wasm")).includes(Buffer.from("Running the eval against 22 small repos."))) {
  throw new Error("console fixture data is embedded in the web bundle");
}

const chrome = [process.env.CHROME, "google-chrome", "chromium", "chromium-browser", "chrome-headless-shell"]
  .find((name) => name && spawnSync(name, ["--version"]).status === 0);
if (!chrome) throw new Error("no Chromium found: set CHROME to its path");

const server = remote ? null : createServer((req, res) => {
  const { pathname } = new URL(req.url, "http://localhost");
  const file = join(root, pathname === "/" ? "index.html" : pathname);
  try {
    if (!file.startsWith(root + sep)) throw new Error("outside the bundle");
    const body = readFileSync(file);
    res.writeHead(200, { "content-type": TYPES[extname(file)] ?? "application/octet-stream" });
    res.end(body);
  } catch {
    res.writeHead(404).end();
  }
});
if (server) await new Promise((done) => server.listen(0, "127.0.0.1", done));

const profile = mkdtempSync(join(tmpdir(), "web-test-"));
// No sandbox: CI's Ubuntu refuses it, and the only page opened is our own.
const browser = spawn(
  chrome,
  ["--headless", "--no-sandbox", "--remote-debugging-port=0", `--user-data-dir=${profile}`,
    "--window-size=1280,800", "about:blank"],
  { stdio: ["ignore", "ignore", "pipe"] },
);

const errors = [];
let socket;
try {
  const port = await new Promise((done, fail) => {
    let said = "";
    browser.stderr.on("data", (chunk) => {
      said += chunk;
      const found = said.match(/DevTools listening on ws:\/\/[^:]+:(\d+)\//);
      if (found) done(found[1]);
    });
    browser.on("exit", () => fail(new Error(`the browser exited:\n${said}`)));
  });
  const pages = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
  socket = new WebSocket(pages.find((page) => page.type === "page").webSocketDebuggerUrl);
  await new Promise((done, fail) => {
    socket.onopen = done;
    socket.onerror = () => fail(new Error("no DevTools connection"));
  });

  const waiting = new Map();
  let sent = 0;
  const call = (method, params = {}) =>
    new Promise((done, fail) => {
      waiting.set(++sent, { done, fail });
      socket.send(JSON.stringify({ id: sent, method, params }));
      setTimeout(() => fail(new Error(`no answer to ${method}: the page hangs`)), DRAW_MS).unref();
    });
  socket.onmessage = ({ data }) => {
    const { id, result, error, method, params } = JSON.parse(data);
    if (id) {
      const { done, fail } = waiting.get(id);
      return error ? fail(new Error(error.message)) : done(result);
    }
    if (method === "Runtime.exceptionThrown") {
      const thrown = params.exceptionDetails;
      errors.push(`uncaught: ${thrown.exception?.description ?? thrown.text}`);
    } else if (method === "Runtime.consoleAPICalled" && ["error", "assert"].includes(params.type)) {
      errors.push(`console.${params.type}: ${params.args.map((a) => a.value ?? a.description).join(" ")}`);
    } else if (method === "Log.entryAdded" && params.entry.level === "error") {
      errors.push(`browser: ${params.entry.text} ${params.entry.url ?? ""}`);
    } else if (method === "Inspector.targetCrashed") {
      errors.push("the page crashed");
    }
  };

  const evaluate = async (expression) =>
    (await call("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true })).result.value;

  await call("Runtime.enable");
  await call("Log.enable");
  await call("Inspector.enable");
  await call("Page.enable");
  // The window flag above leaves the page 600 points tall in headless Chrome; the viewport is 1280 by 800.
  await call("Emulation.setDeviceMetricsOverride", { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
  await call("Page.navigate", { url: remote ? input : `http://127.0.0.1:${server.address().port}/` });

  // The app draws on a canvas; its accessibility mirror holds the words.
  const text = () => evaluate(`document.querySelector("[data-rune-a11y]")?.innerHTML ?? ""`);
  const start = Date.now();
  let seen = "";
  // The app sets `yardHomeRead` once every read Home started has landed (`src/web.rs`).
  let read = false;
  while (errors.length === 0 && !(read && HOME.every((word) => seen.includes(word)))) {
    if (Date.now() - start > DRAW_MS) {
      errors.push(`no sample Home after ${DRAW_MS / 1000} s; the page holds: ${seen.slice(0, 2000)}`);
      break;
    }
    await sleep(200);
    seen = await text();
    read = await evaluate(`globalThis.yardHomeRead === true`);
  }
  const drawn = Date.now() - start;
  // One more frame, and the tasks it queued: what the last read's landing set off has run.
  await evaluate(`new Promise((done) => requestAnimationFrame(() => setTimeout(done)))`);
  if (await evaluate(`!!document.querySelector("[data-rune-panicked], [data-rune-error]")`)) {
    errors.push("the app panicked");
  }
  if (process.env.SHOT) {
    const shot = await call("Page.captureScreenshot");
    const png = Buffer.from(shot.data, "base64");
    writeFileSync(process.env.SHOT, png);
    // A PNG's header holds its width and height, as big-endian numbers at bytes 16 and 20.
    const [width, height] = [png.readUInt32BE(16), png.readUInt32BE(20)];
    if (width !== 1280 || height !== 800) errors.push(`the screenshot is ${width}x${height}, not 1280x800`);
  }
  if (errors.length === 0) console.log(`ok: the sample Home drew in ${drawn} ms with no error`);
} finally {
  socket?.close();
  if (browser.exitCode === null) {
    const gone = new Promise((done) => browser.once("exit", done));
    browser.kill();
    await gone;
  }
  server?.close();
  rmSync(profile, { recursive: true, force: true, maxRetries: 5 });
}

if (errors.length > 0) {
  console.error(errors.join("\n"));
  process.exit(1);
}
