"use strict";
// A failed Chrome start must not stop a job when a fresh start can succeed.
const { test } = require("node:test");
const assert = require("node:assert/strict");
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
setInterval(() => {}, 1000);
`;

for (const mode of ["recover", "fail"]) test(`Chrome ${mode} after a missing port`, async () => {
  const work = fs.mkdtempSync(path.join(os.tmpdir(), "yard-chrome-test-"));
  const script = path.join(work, "fake.js"), log = path.join(work, "attempts");
  fs.writeFileSync(script, fake);
  let browser;
  try {
    if (mode === "recover") {
      const started = await startChrome(process.execPath, [script, log, mode], work, 600);
      browser = started.browser;
      assert.equal(started.port, 12345);
    } else {
      await assert.rejects(startChrome(process.execPath, [script, log, mode], work, 600), /Chrome did not start/);
    }
    const profiles = fs.readFileSync(log, "utf8").trim().split("\n");
    assert.equal(profiles.length, 2);
    assert.notEqual(profiles[0], profiles[1]);
  } finally {
    if (browser) browser.kill("SIGKILL");
    fs.rmSync(work, { recursive: true, force: true });
  }
});
