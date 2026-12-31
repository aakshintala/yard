"use strict";
/* Starting Chrome is kept separate so its readiness behavior can be tested without a browser. */
const { spawn } = require("node:child_process");
const path = require("node:path");
const { devtoolsPort } = require("./ready_file.js");

async function startChrome(chrome, args, work, ms) {
  const profile = path.join(work, "profile");
  const browser = spawn(chrome, [...args, `--user-data-dir=${profile}`], { stdio: "ignore" });
  try {
    const port = await devtoolsPort(profile, ms);
    return { browser, port };
  } catch (error) {
    browser.kill("SIGKILL");
    throw error;
  }
}
module.exports = { startChrome };
