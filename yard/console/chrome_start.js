"use strict";
/* Starting Chrome is kept separate so its readiness behavior can be tested without a browser.
   A start that fails says, for each attempt, whether Chrome had exited and the end of what it wrote to stderr: that
   tells a crash, a hang and a slow start apart (t-3538). */
const { spawn } = require("node:child_process");
const fs = require("node:fs");
const path = require("node:path");
const { devtoolsPort } = require("./ready_file.js");

const STDERR_KEPT = 4000;

// What `browser` came to, read before it is killed.
function stateOf(browser) {
  if (browser.pid === undefined) return "Chrome never ran";
  if (browser.signalCode !== null) return `Chrome had exited on ${browser.signalCode}`;
  if (browser.exitCode !== null) return `Chrome had exited with code ${browser.exitCode}`;
  return "Chrome was still running";
}

async function startChrome(chrome, args, work, ms) {
  const failures = [];
  for (let attempt = 1; ; attempt++) {
    const profile = fs.mkdtempSync(path.join(work, "profile-"));
    const browser = spawn(chrome, [...args, `--user-data-dir=${profile}`], { stdio: ["ignore", "ignore", "pipe"] });
    // Read for as long as Chrome runs, or a full pipe would block it.
    let stderr = "";
    browser.stderr.setEncoding("utf8").on("data", text => { stderr = (stderr + text).slice(-STDERR_KEPT); });
    const controller = new AbortController();
    const failedToSpawn = new Promise((_, reject) => browser.once("error", reject));
    // Not "close": that also waits for Chrome's helper processes to let go of stderr.
    const gone = new Promise(resolve => browser.once("exit", resolve).once("error", resolve));
    try {
      const port = await Promise.race([devtoolsPort(profile, ms, controller.signal), failedToSpawn]);
      return { browser, port };
    } catch (error) {
      failures.push(`attempt ${attempt}: ${error.message}; ${stateOf(browser)}; `
        + (stderr.trim() ? `the end of its stderr:\n${stderr.trim()}` : "its stderr was empty"));
      controller.abort();
      browser.kill("SIGKILL");
      await gone;
      browser.stderr.destroy();
      fs.rmSync(profile, { recursive: true, force: true });
      if (error.code !== "READY_FILE_NEVER_WRITTEN" || attempt === 2) {
        throw new Error(`Chrome did not start after ${attempt === 1 ? "one attempt" : "two attempts"}:\n${failures.join("\n")}`, { cause: error });
      }
    }
  }
}
module.exports = { startChrome };
