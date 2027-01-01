"use strict";
/* Starting Chrome is kept separate so its readiness behavior can be tested without a browser. */
const { spawn } = require("node:child_process");
const fs = require("node:fs");
const path = require("node:path");
const { devtoolsPort } = require("./ready_file.js");

async function startChrome(chrome, args, work, ms) {
  for (let attempt = 0; attempt < 2; attempt++) {
    const profile = fs.mkdtempSync(path.join(work, "profile-"));
    const browser = spawn(chrome, [...args, `--user-data-dir=${profile}`], { stdio: "ignore" });
    const controller = new AbortController();
    const failedToSpawn = new Promise((_, reject) => browser.once("error", reject));
    const closed = new Promise(resolve => browser.once("close", resolve));
    try {
      const port = await Promise.race([devtoolsPort(profile, ms, controller.signal), failedToSpawn]);
      return { browser, port };
    } catch (error) {
      controller.abort();
      browser.kill("SIGKILL");
      await closed;
      fs.rmSync(profile, { recursive: true, force: true });
      if (error.code !== "READY_FILE_NEVER_WRITTEN") throw error;
      if (attempt === 1) throw new Error(`Chrome did not start after two attempts: ${error.message}`);
    }
  }
}
module.exports = { startChrome };
