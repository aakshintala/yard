"use strict";
// A failed Chrome start must not stop a job when a fresh start can succeed, and one that fails twice says why.
const { describe, test } = require("node:test");
const assert = require("node:assert/strict");
const { spawn } = require("node:child_process");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { startChrome } = require("./chrome_start.js");

const fake = `
const fs = require('node:fs');
const path = require('node:path');
const [log, mode, flag] = process.argv.slice(2);
const profile = flag.slice('--user-data-dir='.length);
fs.appendFileSync(log, profile + '\\n');
const attempts = fs.readFileSync(log, 'utf8').trim().split('\\n').length;
if (mode === 'recover' && attempts === 2) {
  fs.mkdirSync(profile, { recursive: true });
  fs.writeFileSync(path.join(profile, 'DevToolsActivePort'), '12345\\n/devtools/browser/example\\n');
}
if (mode === 'exit') {
  fs.writeSync(2, 'words of attempt ' + attempts + '\\n');
  if (attempts === 1) process.exit(7);
  process.kill(process.pid, 'SIGKILL');
}
if (mode === 'hang') {
  // More than a pipe holds: it gets to its last words only if someone reads the rest.
  process.stderr.write('first words' + 'x'.repeat(300000) + '\\n');
  process.stderr.write('last words of attempt ' + attempts + '\\n');
}
setInterval(() => {}, 1000);
`;

const failures = {
  exit: [/attempt 1: .*never written; Chrome had exited with code 7; .*\nwords of attempt 1\n/,
    /attempt 2: .*never written; Chrome had exited on SIGKILL; .*\nwords of attempt 2$/],
  hang: [/attempt 1: .*never written; Chrome was still running; .*\nx+\nlast words of attempt 1\n/,
    /attempt 2: .*never written; Chrome was still running; .*\nx+\nlast words of attempt 2$/],
};

describe("Chrome start", { concurrency: true }, () => {
  for (const mode of ["recover", "exit", "hang"]) test(`Chrome ${mode} after a missing port`, async () => {
    const work = fs.mkdtempSync(path.join(os.tmpdir(), "yard-chrome-test-"));
    const script = path.join(work, "fake.js"), log = path.join(work, "attempts");
    fs.writeFileSync(script, fake);
    let browser;
    try {
      const start = startChrome(process.execPath, [script, log, mode], work, 1500);
      if (mode === "recover") {
        const started = await start;
        browser = started.browser;
        assert.equal(started.port, 12345);
      } else {
        await assert.rejects(start, error => {
          assert.match(error.message, /^Chrome did not start after two attempts/);
          for (const said of failures[mode]) assert.match(error.message, said);
          assert.doesNotMatch(error.message, /first words/, "only the end of a long stderr is kept");
          return true;
        });
      }
      const profiles = fs.readFileSync(log, "utf8").trim().split("\n");
      assert.equal(profiles.length, 2);
      assert.notEqual(profiles[0], profiles[1]);
    } finally {
      if (browser) browser.kill("SIGKILL");
      fs.rmSync(work, { recursive: true, force: true });
    }
  });

  // The callers run as the Rust tests run them: the scripts side by side, stderr a pipe. It is nearly full and is read
  // only once the start has failed, so a caller that exits before its words are out loses the end of them.
  for (const caller of ["files_browser.js", "live_files_browser.js"]) test(`${caller} gets a failed start's words out`, async () => {
    const work = fs.mkdtempSync(path.join(os.tmpdir(), "yard-chrome-test-"));
    const at = name => path.join(work, name);
    try {
      fs.copyFileSync(path.join(__dirname, "../src/service/console/tests", caller), at(caller));
      fs.writeFileSync(at("fake.js"), fake);
      fs.writeFileSync(at("chrome"), `#!/bin/sh
for flag; do :; done
exec '${process.execPath}' '${at("fake.js")}' '${at("attempts")}' hang "$flag"
`, { mode: 0o755 });
      // The real start, with a shorter wait for the port.
      fs.writeFileSync(at("chrome_start.js"), `
const { startChrome } = require(${JSON.stringify(path.join(__dirname, "chrome_start.js"))});
exports.startChrome = (chrome, args, work) => startChrome(chrome, args, work, 1500)
  .finally(() => require("node:fs").writeFileSync(${JSON.stringify(at("failed"))}, ""));
`);
      const args = caller === "files_browser.js" ? ["http://127.0.0.1:1", "session", "1:top", work] : ["http://127.0.0.1:1", "session", work];
      const run = spawn("sh", ["-c", `
{ head -c 61440 /dev/zero >&2; "$@" >/dev/null; echo "exit $?" >&2; } 2>&1 </dev/null |
{ n=0; while [ ! -e '${at("failed")}' ] && [ $n -lt 300 ]; do sleep 0.1; n=$((n + 1)); done; sleep 0.5; cat; }`,
        "sh", process.execPath, at(caller), at("chrome"), ...args], { stdio: ["ignore", "pipe", "inherit"] });
      let said = "";
      run.stdout.setEncoding("utf8").on("data", text => { said += text; });
      await new Promise(resolve => run.once("close", resolve));
      said = said.replaceAll("\0", "");
      assert.match(said, /attempt 1: .*Chrome was still running; .*\nx+\nlast words of attempt 1\n/);
      assert.match(said, /attempt 2: .*Chrome was still running; .*\nx+\nlast words of attempt 2\n/);
      assert.match(said, /\nexit 1\n$/);
    } finally {
      fs.rmSync(work, { recursive: true, force: true });
    }
  });
});
