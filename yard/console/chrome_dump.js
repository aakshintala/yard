"use strict";
/* For the browser tests only; the console never serves this file. browser.test.js starts a fresh headless Chrome for
   each page it dumps. On a host running many checks at once, a launch sometimes dies before it loads the page, for
   reasons that are Chrome's and not the page's (t-533): its teardown watchdog fires ("Teardown watchdog expired"),
   or dyld cannot load the framework from the per-launch code_sign_clone copy of the app ("Library not loaded").
   dumpDom retries such a launch, up to `tries` launches in all, and rejects on any other failure, a timeout, or the
   last failed launch, so a crash the page causes still fails the test. launchDevtools does the same for a Chrome
   started with --remote-debugging-port, which the key and pointer tests drive over the DevTools protocol. */
const fs = require("node:fs");
const path = require("node:path");
const { execFile, spawn } = require("node:child_process");
const { devtoolsPort } = require("./ready_file.js");

const LAUNCH_FAILURE = /Teardown watchdog expired|Library not loaded: .*Google Chrome Framework|Trying to load the allocator multiple times/;
const launchFailed = e => !e.killed && e.code !== "ETIMEDOUT" && LAUNCH_FAILURE.test(String(e.stderr || ""));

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

/* Starts Chrome with `args`, which name `profile` as its --user-data-dir, and resolves to { proc, port } once it
   writes its DevTools port. A launch that exits first with a launch failure on stderr is retried; any other exit, or
   no port in time, rejects. The caller kills `proc`. */
function launchDevtools(chrome, args, profile, tries = 3, log = console.log, portMs = 20000) {
  const attempt = async n => {
    fs.rmSync(path.join(profile, "DevToolsActivePort"), { force: true });
    const proc = spawn(chrome, args, { stdio: ["ignore", "ignore", "pipe"] });
    let err = "";
    proc.stderr.on("data", d => { if (err.length < 1 << 16) err += d; });
    const exited = new Promise(r => proc.once("exit", (code, signal) => r({ code, signal })));
    const got = await Promise.race([devtoolsPort(profile, portMs).then(port => ({ port }), error => ({ error })), exited.then(exit => ({ exit }))]);
    if (got.port) return { proc, port: got.port };
    if (got.error) {
      // No port in time: stop Chrome and wait for it to go, so no process outlives the caller's profile cleanup.
      proc.kill();
      await Promise.race([exited, new Promise(r => setTimeout(r, 5000))]);
      throw got.error;
    }
    // Let stderr drain after the exit, without waiting on a helper that may hold it open.
    await Promise.race([new Promise(r => proc.once("close", r)), new Promise(r => setTimeout(r, 1000))]);
    const e = new Error(`Chrome exited (code ${got.exit.code}, signal ${got.exit.signal}) before its DevTools port: ${err.trim().slice(-2000)}`);
    e.stderr = err;
    if (n < tries && launchFailed(e)) {
      log(`browser.test.js: Chrome failed to launch (launch ${n} of ${tries}), retrying: ${err.split("\n").filter(l => LAUNCH_FAILURE.test(l))[0]}`);
      return attempt(n + 1);
    }
    throw e;
  };
  return attempt(1);
}

module.exports = { dumpDom, launchDevtools, launchFailed };
