"use strict";
/* For the browser tests only; the console never serves this file. A ready file is one another process writes to say
   it has started, such as Chrome's DevToolsActivePort. Its writer may not write it whole at once, so a reader that
   goes as soon as the file exists can see part of it (t-421, t-429). Every test reads a ready file through
   readyFile, which waits until `parse` makes something of the content. `parse` returns undefined while the content is
   not complete. An AbortSignal ends the wait early, rejecting. The Rust test that runs files_browser.js writes this file
   beside that script. */
const fs = require("node:fs");
const path = require("node:path");

async function readyFile(file, parse, ms = 20000, signal) {
  const end = Date.now() + ms;
  for (;;) {
    if (signal && signal.aborted) throw new Error(`${file}: wait cancelled`);
    let text = null;
    try { text = fs.readFileSync(file, "utf8"); } catch {}
    const value = text === null ? undefined : parse(text);
    if (value !== undefined) return value;
    if (Date.now() > end) {
      const error = new Error(`${file}: not complete after ${ms} ms: ` + (text === null ? "never written" : JSON.stringify(text)));
      if (text === null) error.code = "READY_FILE_NEVER_WRITTEN";
      throw error;
    }
    await new Promise(r => setTimeout(r, 50));
  }
}

/* Chrome's DevTools port. DevToolsActivePort holds the port on its first line and the browser's socket path on its
   second, so the second line's start shows the first is whole. */
const parseDevtoolsActivePort = text => {
  const [port, socket] = text.split("\n");
  return /^[1-9]\d*$/.test(port) && /^\/devtools\/browser\/./.test(socket || "") ? Number(port) : undefined;
};
const devtoolsPort = (profile, ms, signal) => readyFile(path.join(profile, "DevToolsActivePort"), parseDevtoolsActivePort, ms, signal);

module.exports = { readyFile, devtoolsPort, parseDevtoolsActivePort };
