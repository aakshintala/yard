"use strict";
/* chrome_dump.js retries a Chrome launch that died for Chrome's own reasons, and only that (t-533). Each case runs a
   fake Chrome, a shell script, so no browser is needed. */
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const assert = require("node:assert/strict");
const { dumpDom, launchDevtools } = require("./chrome_dump.js");

const dir = fs.mkdtempSync(path.join(os.tmpdir(), "yard-chrome-dump-"));
// A fake Chrome that fails its first `fails` launches with `stderr` and exit 1, then prints the DOM.
const fake = (name, fails, stderr) => {
  const file = path.join(dir, name), count = path.join(dir, name + ".count");
  fs.writeFileSync(file, `#!/bin/bash
n=$(cat '${count}' 2>/dev/null || echo 0); echo $((n + 1)) > '${count}'
if [ "$n" -lt ${fails} ]; then echo '${stderr}' >&2; exit 1; fi
echo '<html>ok</html>'
`, { mode: 0o755 });
  return { file, launches: () => Number(fs.readFileSync(count, "utf8")) };
};
const quiet = () => {};
// A fake Chrome for DevTools: fails its first `fails` launches like `fake`, then writes the port file into the
// --user-data-dir it was given and stays up until killed.
const fakeDevtools = (name, fails, stderr) => {
  const file = path.join(dir, name), count = path.join(dir, name + ".count");
  fs.writeFileSync(file, `#!/bin/bash
n=$(cat '${count}' 2>/dev/null || echo 0); echo $((n + 1)) > '${count}'
if [ "$n" -lt ${fails} ]; then echo '${stderr}' >&2; exit 1; fi
for a in "$@"; do case "$a" in --user-data-dir=*) p="\${a#--user-data-dir=}";; esac; done
printf '4321\\n/devtools/browser/x\\n' > "$p/DevToolsActivePort"
exec sleep 60
`, { mode: 0o755 });
  return { file, launches: () => Number(fs.readFileSync(count, "utf8")) };
};
const launch = async (c, tries = 3) => {
  const prof = fs.mkdtempSync(path.join(dir, "prof-"));
  const { proc, port } = await launchDevtools(c.file, [`--user-data-dir=${prof}`], prof, tries, quiet);
  proc.kill();
  return port;
};

(async () => {
  try {
    for (const [name, err] of [
      ["watchdog", "Teardown watchdog expired; recording dump and terminating."],
      ["dyld", "dyld: Library not loaded: @executable_path/../Frameworks/Google Chrome Framework.framework/Versions/1/Google Chrome Framework"],
    ]) {
      const c = fake(name, 1, err);
      assert.equal((await dumpDom(c.file, [], {}, 3, quiet)).trim(), "<html>ok</html>", `${name}: a failed launch is retried`);
      assert.equal(c.launches(), 2, `${name}: Chrome launched twice`);
    }

    const stuck = fake("stuck", 5, "Teardown watchdog expired; recording dump and terminating.");
    await assert.rejects(dumpDom(stuck.file, [], {}, 3, quiet), /Command failed/, "a launch that keeps failing fails the test");
    assert.equal(stuck.launches(), 3, "it gives up after three launches");

    const other = fake("other", 1, "Received signal 11 SEGV_MAPERR");
    await assert.rejects(dumpDom(other.file, [], {}, 3, quiet), /Command failed/, "any other crash fails at once");
    assert.equal(other.launches(), 1, "it is not retried");

    const dt = fakeDevtools("dt", 1, "Teardown watchdog expired; recording dump and terminating.");
    assert.equal(await launch(dt), 4321, "devtools: a failed launch is retried and the port read");
    assert.equal(dt.launches(), 2, "devtools: Chrome launched twice");

    const dtStuck = fakeDevtools("dtstuck", 5, "Teardown watchdog expired; recording dump and terminating.");
    await assert.rejects(launch(dtStuck), /before its DevTools port/, "devtools: a launch that keeps failing fails the test");
    assert.equal(dtStuck.launches(), 3, "devtools: it gives up after three launches");

    const dtOther = fakeDevtools("dtother", 1, "Received signal 11 SEGV_MAPERR");
    await assert.rejects(launch(dtOther), /SEGV_MAPERR/, "devtools: any other crash fails at once");
    assert.equal(dtOther.launches(), 1, "devtools: it is not retried");

    console.log("chrome_dump.test.js: ok");
  } catch (e) {
    console.error("FAIL", e.message);
    process.exitCode = 1;
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
})();
