"use strict";
/* chrome_dump.js retries a Chrome launch that died for Chrome's own reasons, and only that (t-533). Each case runs a
   fake Chrome, a shell script, so no browser is needed. */
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const assert = require("node:assert/strict");
const { execFileSync } = require("node:child_process");
const { failureLine, dumpDom, launchDevtools, launchFailed } = require("./chrome_dump.js");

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
const launch = async c => {
  const prof = fs.mkdtempSync(path.join(dir, "prof-"));
  const { port, stop } = await launchDevtools(c.file, [`--user-data-dir=${prof}`], prof, { log: quiet });
  await stop();
  return port;
};
// Waits for a fake to write its ready marker. Each fake writes it first, then execs sleep, so a test acts on a
// process that is up, and nothing here is a timer racing the fake's start.
const marker = async file => {
  for (let i = 0; !fs.existsSync(file); i++) { assert.ok(i < 400, `${path.basename(file)}: the fake started within 10 s`); await new Promise(r => setTimeout(r, 25)); }
};
// A zombie is dead: under a systemd lane an orphan goes to a subreaper that may be slow to reap it (t-923).
const alive = pid => {
  try { process.kill(pid, 0); } catch { return false; }
  try {
    const state = process.platform === "linux"
      ? (s => s.slice(s.lastIndexOf(")") + 2, s.lastIndexOf(")") + 3))(fs.readFileSync(`/proc/${pid}/stat`, "utf8"))
      : execFileSync("ps", ["-o", "stat=", "-p", String(pid)], { encoding: "utf8" }).trim();
    return !state.startsWith("Z");
  } catch { return false; }
};

(async () => {
  try {
    for (const [name, err] of [
      ["watchdog", "Teardown watchdog expired; recording dump and terminating."],
      ["allocator", "[1:1:ERROR:allocator_shim] Trying to load the allocator multiple times. This is *not* supported."],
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

    // A dump that is aborted is not retried, even when its stderr carries a launch-failure line. The fake writes that
    // line, then its marker; the test aborts once the marker is there.
    const slow = path.join(dir, "slow"), slowReady = path.join(dir, "slow.ready");
    fs.writeFileSync(slow, `#!/bin/bash
echo 'Teardown watchdog expired; recording dump and terminating.' >&2
touch '${slowReady}'
exec sleep 30
`, { mode: 0o755 });
    const abort = new AbortController(), retries = [];
    const aborted = assert.rejects(dumpDom(slow, [], { signal: abort.signal }, 3, line => retries.push(line)), e => e.code === "ABORT_ERR" && /Teardown watchdog expired/.test(e.stderr), "an aborted dump fails, with the launch-failure line on its stderr");
    await marker(slowReady);
    abort.abort();
    await aborted;
    assert.deepEqual(retries, [], "an aborted dump is not retried");

    // The other ways a dump ends without Chrome's own exit are not launch failures either, with the line on stderr.
    const line = "Teardown watchdog expired; recording dump and terminating.";
    assert.ok(launchFailed({ code: 1, stderr: line }), "a plain exit with the line is a launch failure");
    assert.ok(!launchFailed({ killed: true, signal: "SIGTERM", stderr: line }), "a timed-out dump (execFile kills it, so killed is set) is not");
    assert.ok(!launchFailed({ code: "ETIMEDOUT", stderr: line }), "ETIMEDOUT is not");
    assert.ok(!launchFailed({ code: "ABORT_ERR", stderr: line }), "an abort is not");

    // A DevTools launch that never writes its port rejects once Chrome and its helper are gone, though they ignore
    // SIGTERM (an ignored signal is inherited, and stays ignored across exec). The fake writes its helper's pid, then
    // its own as the marker; the test ends the wait for the port once the marker is there.
    const pidFile = path.join(dir, "silent.pid"), childFile = path.join(dir, "silent.child"), silent = path.join(dir, "silent");
    fs.writeFileSync(silent, `#!/bin/bash
trap '' TERM
sleep 60 &
echo $! > '${childFile}'
echo $$ > '${pidFile}'
wait
`, { mode: 0o755 });
    const prof = fs.mkdtempSync(path.join(dir, "prof-"));
    const give = new AbortController();
    const silentLaunch = assert.rejects(launchDevtools(silent, [`--user-data-dir=${prof}`], prof, { log: quiet, graceMs: 200, signal: give.signal }), /wait cancelled/, "devtools: no port rejects");
    await marker(pidFile);
    give.abort();
    await silentLaunch;
    assert.ok(!alive(Number(fs.readFileSync(pidFile, "utf8"))), "devtools: Chrome is dead when the launch rejects, though it ignored SIGTERM");
    const helper = Number(fs.readFileSync(childFile, "utf8"));
    for (let i = 0; alive(helper) && i < 200; i++) await new Promise(r => setTimeout(r, 25)); // it dies with Chrome; its reaper may lag, so a zombie counts as dead
    assert.ok(!alive(helper), "devtools: Chrome's helper process is dead too");

    // Chrome that writes its port and then dies of a launch failure before it serves a page is retried (t-685).
    {
      const file = path.join(dir, "lateDie"), count = file + ".count";
      fs.writeFileSync(file, `#!/bin/bash
n=$(cat '${count}' 2>/dev/null || echo 0); echo $((n + 1)) > '${count}'
for a in "$@"; do case "$a" in --user-data-dir=*) p="\${a#--user-data-dir=}";; esac; done
printf '4321\\n/devtools/browser/x\\n' > "$p/DevToolsActivePort"
if [ "$n" -lt 1 ]; then echo 'Teardown watchdog expired; recording dump and terminating.' >&2; exit 1; fi
exec sleep 60
`, { mode: 0o755 });
      const prof3 = fs.mkdtempSync(path.join(dir, "prof-"));
      const launches = () => Number(fs.readFileSync(count, "utf8"));
      const { stop } = await launchDevtools(file, [`--user-data-dir=${prof3}`], prof3, { log: quiet, probe: () => launches() > 1 ? Promise.resolve() : new Promise(() => {}) });
      await stop();
      assert.equal(launches(), 2, "devtools: a launch failure after the port was written is retried");
    }

    // A launch that dies and is retried, or fails for good, leaves nothing polling for the port: a process that runs
    // one launch and nothing else ends at once, not after the 20 s port wait.
    const crash = path.join(dir, "crash");
    fs.writeFileSync(crash, "#!/bin/bash\necho 'Received signal 11 SEGV_MAPERR' >&2\nexit 1\n", { mode: 0o755 });
    const prof2 = fs.mkdtempSync(path.join(dir, "prof-"));
    const started = Date.now();
    const out = execFileSync(process.execPath, ["-e", `
      const { launchDevtools } = require(${JSON.stringify(path.join(__dirname, "chrome_dump.js"))});
      launchDevtools(${JSON.stringify(crash)}, [], ${JSON.stringify(prof2)}).catch(e => console.log("rejected"));
    `], { timeout: 10000, encoding: "utf8" });
    assert.equal(out.trim(), "rejected", "devtools: the crashed launch rejects");
    assert.ok(Date.now() - started < 8000, "devtools: nothing keeps polling for the port after Chrome exits");

    // Chrome that hangs on its first launch and never writes its port (t-993) is started once more, in a fresh profile dir.
    {
      const slow = path.join(dir, "slow"), slowCount = path.join(dir, "slow.count");
      fs.writeFileSync(slow, `#!/bin/bash
n=$(cat '${slowCount}' 2>/dev/null || echo 0); echo $((n + 1)) > '${slowCount}'
for a in "$@"; do case "$a" in --user-data-dir=*) p="\${a#--user-data-dir=}";; esac; done
echo "$p" >> '${slowCount}.dirs'
if [ "$n" -lt 1 ]; then exec sleep 60; fi
printf '4321\\n/devtools/browser/x\\n' > "$p/DevToolsActivePort"
exec sleep 60
`, { mode: 0o755 });
      const prof3 = fs.mkdtempSync(path.join(dir, "prof-"));
      const { port, stop } = await launchDevtools(slow, [`--user-data-dir=${prof3}`], prof3, { log: quiet, portMs: 500, graceMs: 200 });
      const dirs = fs.readFileSync(slowCount + ".dirs", "utf8").trim().split("\n");
      assert.equal(dirs.length, 2, "devtools: two launches");
      assert.equal(dirs[0], prof3, "devtools: the first launch uses the given profile");
      assert.notEqual(dirs[1], prof3, "devtools: the retry uses a fresh profile dir");
      assert.ok(fs.existsSync(dirs[1]), "devtools: the retry's profile dir exists while Chrome runs");
      await stop();
      assert.ok(!fs.existsSync(dirs[1]), "devtools: stop() removes the retry's profile dir");
      assert.equal(port, 4321, "devtools: a first launch that never wrote its port is retried once");
    }

    // Chrome that never writes its port on either try rejects as the host's failure, naming both tries, and leaves no
    // profile dir of its own behind (t-993).
    {
      const hung = path.join(dir, "hung"), hungCount = path.join(dir, "hung.count");
      fs.writeFileSync(hung, `#!/bin/bash
n=$(cat '${hungCount}' 2>/dev/null || echo 0); echo $((n + 1)) > '${hungCount}'
for a in "$@"; do case "$a" in --user-data-dir=*) echo "\${a#--user-data-dir=}" >> '${hungCount}.dirs';; esac; done
exec sleep 60
`, { mode: 0o755 });
      const prof4 = fs.mkdtempSync(path.join(dir, "prof-"));
      const e = await launchDevtools(hung, [`--user-data-dir=${prof4}`], prof4, { log: quiet, portMs: 300, graceMs: 200 }).then(() => null, e => e);
      assert.ok(e && e.infra, "devtools: a Chrome that never starts is an infrastructure failure: " + (e && e.message));
      assert.match(e.message, /first try: .*never written.*second try, in a fresh profile dir: .*never written/, "devtools: the error names both tries");
      assert.equal(Number(fs.readFileSync(hungCount, "utf8")), 2, "devtools: a Chrome that never writes its port is started twice, not more");
      const hungDirs = fs.readFileSync(hungCount + ".dirs", "utf8").trim().split("\n");
      assert.ok(hungDirs.length === 2 && hungDirs[0] === prof4 && hungDirs[1] !== prof4, "devtools: the second try used a fresh profile dir: " + hungDirs);
      assert.ok(!fs.existsSync(hungDirs[1]), "devtools: the retry dir was made and is gone");
      assert.ok(failureLine(e).startsWith("INFRA headless Chrome: "), "devtools: an infrastructure failure prints INFRA");
      // browser.test.js itself, given a Chrome that never starts: INFRA on stderr and a non-zero exit.
      const run = require("node:child_process").spawnSync(process.execPath, [path.join(__dirname, "browser.test.js")], { env: { ...process.env, CHROME: hung, YARD_CHROME_PORT_MS: "300" }, encoding: "utf8", timeout: 60000 });
      assert.equal(run.status, 1, "devtools: browser.test.js exits 1 when Chrome never starts: " + run.stderr);
      assert.match(run.stderr, /^INFRA headless Chrome: Chrome never started/m, "devtools: browser.test.js prints INFRA, not FAIL: " + run.stderr);
      assert.equal(failureLine(new Error("x")), "FAIL headless Chrome: x", "devtools: a page failure prints FAIL");
      assert.deepEqual(fs.readdirSync(dir).filter(f => f.startsWith(path.basename(prof4) + "-retry-")), [], "devtools: the retry's profile dir is removed");
    }

    console.log("chrome_dump.test.js: ok");
  } catch (e) {
    console.error("FAIL", e.message);
    process.exitCode = 1;
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
})();
