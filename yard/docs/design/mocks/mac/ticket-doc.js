// PROTOTYPE, throwaway: a ticket as a document plus its activity, in phases. mock-ticket.html draws it as the page's one card;
// mock-tickets.html draws the same card beside the list (?open=t-428). TICKET.card(id, opts) returns the card's inside.
// Weight scale: title 24/650 > status 16/500 > section headings 17/600 > phase headers 14/600 > body 15/400 > steps 13/400 quiet.
(() => {
  const CSS = `
code { font: 13px ui-monospace, SFMono-Regular, Menlo, monospace; background: var(--ballast); padding: 1px 4px; border-radius: 4px; }
a { color: var(--owner); }
/* header */
.top .back { color: var(--quiet); text-decoration: none; font-size: 14px; display: inline-flex; align-items: center; gap: 4px; margin-right: 14px; }
.top .back:hover { color: var(--ink); }
.top .back svg { width: 16px; height: 16px; }
/* two zones: main 680 + rail 240, gap 40, centred as a pair; under 900px the rail folds under the status block */
.scroll.tk { container-type: inline-size; }
.tdoc { padding: 22px 28px 64px; display: grid; grid-template-columns: minmax(0, 680px); grid-template-areas: "hd" "rail" "bd"; justify-content: center; }
.tdoc .hd { grid-area: hd; } .tdoc .bd { grid-area: bd; } .tdoc .rail { grid-area: rail; }
@container (min-width: 900px) {
  .tdoc { grid-template-columns: minmax(0, 680px) 240px; column-gap: 40px; grid-template-areas: "hd rail" "bd rail"; grid-template-rows: auto 1fr; padding-top: 26px; }
  .tdoc .rail { align-self: start; position: sticky; top: 0; padding-top: 6px; }
}
.tdoc h1 { font-size: 24px; font-weight: 650; line-height: 1.25; margin: 0 0 14px; letter-spacing: -.005em; }
/* status block */
.tdoc .status { display: flex; align-items: center; gap: 12px; padding: 4px 0; }
.tdoc .status .say { flex: 1; min-width: 0; }
.tdoc .status .say b { display: block; font-size: 16px; font-weight: 500; line-height: 1.4; }
.tdoc .status .say small { display: block; color: var(--quiet); font-size: 14px; margin-top: 2px; }
.tdoc .status .acts { display: flex; gap: 8px; flex: none; }
.tdoc .status.parked { background: var(--lamp-soft); border-left: 4px solid var(--lamp); border-radius: 4px 10px 10px 4px; padding: 12px 14px; align-items: center; }
.tdoc .status.parked .say small { color: var(--lamp-ink); }
.tdoc .btn { border: 1px solid var(--rule); background: var(--card); border-radius: 8px; padding: 5px 14px; font-size: 14px; white-space: nowrap; }
.tdoc .btn.pri { background: var(--owner); color: var(--owner-ink); border-color: var(--owner); font-weight: 700; }
/* marks: state and phase */
.mk { flex: none; width: 22px; height: 22px; border-radius: 50%; display: inline-grid; place-items: center; box-sizing: border-box; font-size: 12px; font-weight: 700; font-style: normal; line-height: 1; }
.mk svg { width: 12px; height: 12px; }
.mk.good { background: var(--good); color: var(--owner-ink); }
.mk.run { border: 2.5px solid var(--tick); background: radial-gradient(var(--tick) 32%, transparent 36%); }
.mk.park { background: var(--lamp); color: #3A2B00; }
.mk.done { border: 1.5px solid var(--rule); background: var(--sheet); color: var(--quiet); }
.mk.bad { border: 1.5px solid var(--bad); background: var(--sheet); color: var(--bad); }
/* rail: label over value */
.tdoc .rail { font-size: 14px; }
.tdoc .rail dl { margin: 0; display: grid; grid-template-columns: 1fr 1fr; gap: 12px 24px; }
.tdoc .rail dt { color: var(--quiet); font-size: 12px; } .tdoc .rail dd { margin: 2px 0 0; line-height: 1.4; }
.tdoc .rail dd.q { color: var(--quiet); }
.tdoc .rail dd .lnk { display: block; }
.tdoc .rail .ql { display: flex; gap: 16px; margin-top: 18px; font-size: 13px; }
.tdoc .rail .ql a { color: var(--quiet); }
.tdoc .lb { display: inline-block; font-size: 12px; border-radius: 999px; padding: 0 8px; border: 1px solid; line-height: 1.6; margin: 2px 4px 0 0; text-decoration: none; }
.tdoc .lb.bug { color: var(--lb-bug); border-color: var(--lb-bug-bd); background: var(--lb-bug-bg); } .tdoc .lb.urgent { color: var(--lb-urg); border-color: var(--lb-urg-bd); background: var(--lb-urg-bg); } .tdoc .lb.free { color: var(--lb-free); border-color: var(--lb-free-bd); background: var(--lb-free-bg); }
@container (min-width: 900px) { .tdoc .rail dl { display: block; } .tdoc .rail dl > div + div { margin-top: 16px; } }
/* body and sections */
.tdoc .body { font-size: 15px; line-height: 1.55; margin-top: 20px; }
.tdoc .body p { margin: 0 0 10px; }
.tdoc .tsec { border-top: 1px solid var(--rule); margin-top: 32px; padding-top: 32px; }
.tdoc h2 { font-size: 17px; font-weight: 600; margin: 0 0 10px; display: flex; align-items: baseline; gap: 10px; }
.tdoc h2 small { font-size: 14px; font-weight: 400; color: var(--quiet); }
.tdoc h2 .sp { flex: 1; }
.tdoc h2 button { border: 0; background: none; padding: 0; color: var(--owner); font-size: 14px; font-weight: 400; }
.tdoc h2 button:hover { text-decoration: underline; }
.tdoc ul.done { list-style: none; padding: 0; margin: 0; font-size: 15px; line-height: 1.5; }
.tdoc ul.done li { display: flex; gap: 12px; margin: 0 0 10px; }
.tdoc ul.done li i { flex: none; width: 18px; height: 18px; border-radius: 5px; border: 1.5px solid var(--quiet); margin-top: 2px; display: grid; place-items: center; font-style: normal; font-size: 12px; }
.tdoc ul.done li i.y { background: var(--good); border-color: var(--good); color: var(--owner-ink); cursor: help; }
/* activity: phases on one rail line, steps indented under each */
.tdoc .log { position: relative; margin-top: 6px; }
.tdoc .log::before { content: ""; position: absolute; left: 10px; top: 14px; bottom: 14px; width: 2px; background: var(--rule); }
.tdoc details.ph > summary { list-style: none; cursor: pointer; display: grid; grid-template-columns: 22px minmax(0, 1fr) auto 16px; gap: 12px; align-items: center; padding: 8px 0; position: relative; }
.tdoc details.ph > summary::-webkit-details-marker { display: none; }
.tdoc details.ph > summary .nm { font-size: 14px; font-weight: 600; }
.tdoc details.ph > summary .nm small { font-weight: 400; color: var(--quiet); margin-left: 8px; font-size: 14px; }
.tdoc details.ph > summary time { color: var(--quiet); font-size: 13px; white-space: nowrap; }
.tdoc details.ph > summary .chev { color: var(--quiet); transition: transform .15s; width: 16px; height: 16px; }
.tdoc details.ph[open] > summary .chev { transform: rotate(90deg); }
.tdoc details.ph > summary:hover .nm { text-decoration: underline; text-decoration-color: var(--rule); text-underline-offset: 3px; }
.tdoc details.ph > summary .mk { position: relative; z-index: 1; }
.tdoc .steps { padding: 0 0 8px; }
.tdoc .stp { display: grid; grid-template-columns: 22px minmax(0, 1fr) auto; column-gap: 40px; align-items: start; padding: 3px 0; font-size: 13px; line-height: 1.45; position: relative; }
.tdoc .stp > .d { justify-self: center; margin-top: 6px; width: 6px; height: 6px; border-radius: 50%; background: var(--rule); position: relative; z-index: 1; box-shadow: 0 0 0 2px var(--sheet); }
.tdoc .stp > .t { color: var(--quiet); }
.tdoc .stp > time { color: var(--quiet); font-size: 12px; white-space: nowrap; padding-top: 1px; margin-right: 28px; }
.tdoc .stp .mk { width: 18px; height: 18px; font-size: 10px; justify-self: center; position: relative; z-index: 1; }
.tdoc .stp.bad > .t, .tdoc .stp.park > .t, .tdoc .stp.role > .t, .tdoc .stp.run > .t, .tdoc .stp.tfind > .t { color: var(--ink); }
.tdoc .stp .mk.role { border-radius: 5px; color: #fff; font-size: 10px; }
.tdoc .card { background: var(--card); border: 1px solid var(--rule); border-radius: 8px; padding: 9px 12px; margin-top: 6px; font-size: 13px; line-height: 1.5; color: var(--ink); }
.tdoc .card .res { display: block; color: var(--quiet); margin-top: 4px; }
.tdoc .chip { display: inline-block; font-size: 11px; font-weight: 700; border-radius: 4px; padding: 0 5px; margin-right: 6px; color: var(--lb-urg); background: var(--lb-urg-bg); border: 1px solid var(--lb-urg-bd); }
.tdoc .other { color: var(--quiet); }
/* narrow card on Tickets */
.tdoc.narrow { padding: 8px 22px 44px; } .tdoc.narrow h1 { font-size: 21px; }
.tdoc.narrow .rail { margin-top: 20px; padding: 14px 16px; border-radius: 12px; background: color-mix(in srgb, var(--ink) 4.5%, var(--sheet)); }
.tdoc.narrow .rail dl { gap: 12px 24px; } .tdoc.narrow .rail dt { font-size: 11px; } .tdoc.narrow .rail dd { font-size: 13px; }
.tdoc.narrow .rail .ql { margin-top: 12px; }
.tdoc.narrow .body { margin-top: 28px; }
`;
  document.head.insertAdjacentHTML("beforeend", `<style>${CSS}</style>`);
  const C = { coordinator: "#B4306A", flywheel: "#7B3FA0", surveyor: "#2F5DA8" };
  const CHECK = `<svg viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M2.5 6.2 5 8.6 9.6 3.6"/></svg>`;
  const CHEV = `<svg class="chev" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><path d="M6 3.5 10.5 8 6 12.5"/></svg>`;
  const BACK = `<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><path d="M13 8H3.5M7.5 3.5 3 8l4.5 4.5"/></svg>`;
  const mark = k => k === "good" ? `<i class="mk good">${CHECK}</i>` : k === "run" ? `<i class="mk run"></i>` : k === "park" ? `<i class="mk park">!</i>`
    : k === "bad" ? `<i class="mk bad">✕</i>` : k === "filed" ? `<i class="mk done">+</i>` : `<i class="mk done">${CHECK}</i>`;
  const log = l => ` <a href="#">${l || "log"}</a>`;
  // One step inside a phase. r: routine; bad: a failure; park; run: the step now running; find: a review finding; role: a role's action.
  const step = ([k, at, a]) => {
    const tm = `<time>${at}</time>`;
    if (k === "r") return `<div class="stp"><span class="d"></span><span class="t">${a}</span>${tm}</div>`;
    if (k === "find") return `<div class="stp tfind"><span class="d"></span><span class="t">Review found 1 problem
      <div class="card"><span class="chip">${a.sev}</span><code>${a.file}</code> ${a.text}<span class="res">${a.res}</span></div></span>${tm}</div>`;
    if (k === "role") return `<div class="stp role"><i class="mk role" style="background:${C[a.who]}">${a.who[0].toUpperCase()}</i><span class="t"><b>${a.who[0].toUpperCase() + a.who.slice(1)}</b> ${a.did}
      <div class="card">${a.note}</div></span>${tm}</div>`;
    return `<div class="stp ${k}">${mark(k)}<span class="t">${a}</span>${tm}</div>`;
  };
  // A phase: header row (mark, name, outcome, time range, chevron) and its steps. Open when it holds a failure, a finding or a park, or is current.
  const phase = (p, all) => {
    const hot = p.cur || p.steps.some(s => ["bad", "find", "park", "run"].includes(s[0]));
    return `<details class="ph"${all || hot ? " open" : ""}><summary>${mark(p.mk || "done")}<span class="nm">${p.name}<small>${p.out}</small></span><time>${p.time}</time>${CHEV}</summary>
    <div class="steps">${p.steps.map(step).join("")}</div></details>`;
  };
  const activity = (ps, all) => {
    const n = ps.reduce((a, p) => a + p.steps.length, 0), f = ps.reduce((a, p) => a + p.steps.filter(s => s[0] === "bad").length, 0);
    return `<section class="tsec"><h2>Activity <small>${n} steps, ${f === 1 ? "1 failure" : f + " failures"}</small><span class="sp"></span><button type="button" onclick="this.closest('.tsec').querySelectorAll('details.ph').forEach(d => d.open = true)">Expand all</button></h2>
    <div class="log">${ps.map(p => phase(p, all)).join("")}</div></section>`;
  };
  const TIP = "Claimed by the builder, confirmed in review round 2";
  const done = (y, items) => `<section class="tsec"><h2>Done when <small>${y ? items.length : 0} of ${items.length}</small></h2><ul class="done">${items.map(s => `<li><i class="${y ? "y" : ""}"${y ? ` title="${TIP}"` : ""}>${y ? "✓" : ""}</i><span>${s}</span></li>`).join("")}</ul></section>`;
  const facts = (rows, links) => `<aside class="rail"><dl>${rows.map(([k, v, q]) => `<div><dt>${k}</dt><dd${q ? ` class="q"` : ""}>${v}</dd></div>`).join("")}</dl>
    <div class="ql">${links.map(l => `<a href="#">${l}</a>`).join("")}</div></aside>`;
  const status = (k, say, sub, acts) => `<div class="status ${k}">${mark(k === "merged" ? "good" : k === "running" ? "run" : "park")}<span class="say"><b>${say}</b>${sub ? `<small>${sub}</small>` : ""}</span>${acts ? `<span class="acts">${acts}</span>` : ""}</div>`;

  const T49 = ({ parked = false, all = false }) => {
    const filed = { name: "Filed", out: "by design, from <a href=\"#\">#89</a>", time: "3 Dec 01:14", mk: "filed", steps: [["r", "01:14", "Claimed on the Mac"]] };
    const build = { name: "Build", out: "passed after 1 repair", time: "01:15 to 01:23", steps: [
      ["r", "01:15", "Asked no questions"], ["r", "01:18", "Built c81b5b2"],
      ["bad", "01:20", "The local check failed on c81b5b2" + log()], ["r", "01:22", "Repaired, passed on 7b9c5d2"],
      ["r", "01:23", "Pushed 7b9c5d2"], ["r", "01:23", "Opened PR <a href=\"#\">#253</a>"]] };
    const rev1 = { name: "Review round 1", out: "1 finding, fixed", time: "01:26 to 01:27", steps: [
      ["r", "01:26", "CI passed"],
      ["find", "01:27", { sev: "P2", file: "yard/tests/service.rs:894", text: "changes the service timeout test, but the ticket only asks to rewrite or remove the ignored invariant.", res: "Closed by the fix in round 1" }]] };
    const fixSteps = [["r", "01:30", "Fixed the finding on 6e76fe9"], ["bad", "01:34", "The local check failed after the fix, on 6e76fe9" + log()], ["park", "01:36", "Parked for flywheel: the job failed at the check"]];
    if (parked) {
      const fix = { name: "Fix", out: "check failed, parked for flywheel", time: "01:30 to 01:36", mk: "park", cur: true, steps: fixSteps };
      return { ms: "health", title: true,
        status: status("parked", "Parked for flywheel: the job failed at the check.", "The local check failed after the fix, on 6e76fe9. Parked since 01:36, nobody has answered yet.",
          `<button class="btn pri">Unpark</button><button class="btn">Answer</button>`),
        rail: facts([["State", "Parked for flywheel"], ["Milestone", "<a href=\"#\">health</a>"], ["PR", "<a href=\"#\">#253</a>"], ["Review", "1 round"], ["Cost", "6 jobs, not recorded", 1],
          ["Labels", `<a href="#" class="lb free">area:tests</a><a href="#" class="lb free">flaky</a>`], ["Threads", `<a class="lnk" href="#">#flaky-tests</a>`], ["Filed", "design, 3 Dec"]], ["Changes", "Issue #218"]),
        y: false, acts: [filed, build, rev1, fix] };
    }
    const fix = { name: "Fix", out: "check failed, parked for flywheel 9 h", time: "01:30 to 11:08", steps: [...fixSteps,
      ["role", "11:08", { who: "coordinator", did: "pushed 5e3c539 and unparked", note: "The check failed on main's flaky <code>hook_child_output</code> test, not on this change (t&#8209;8). Rebased on main and reran; it passes." }]] };
    const rev2 = { name: "Review round 2", out: "clean", time: "11:35 to 11:42", steps: [["r", "11:35", "Check passed on 5e3c539"], ["r", "11:35", "Pushed 5e3c539"], ["r", "11:40", "CI passed"], ["r", "11:42", "Verified: no open findings"]] };
    const merged = { name: "Merged", out: "PR #253 as c3fb84f", time: "11:42", mk: "good", steps: [["r", "11:42", "Merged PR <a href=\"#\">#253</a> as c3fb84f"], ["r", "11:42", "Closed issue <a href=\"#\">#218</a>"]] };
    return { ms: "health",
      status: status("merged", "Merged 3 Dec after 2 review rounds."),
      rail: facts([["State", "Merged"], ["Milestone", "<a href=\"#\">health</a>"], ["PR", "<a href=\"#\">#253</a>"], ["Review", "2 rounds"], ["Cost", "8 jobs, not recorded", 1],
        ["Labels", `<a href="#" class="lb free">area:tests</a><a href="#" class="lb free">flaky</a>`],
        ["Threads", `<a class="lnk" href="#">#flaky-tests</a><a class="lnk" href="#">#console</a><a class="lnk" href="#">Coordinator</a>`], ["Filed", "design, 3 Dec"]], ["Changes", "Issue #218"]),
      y: true, acts: [filed, build, rev1, fix, rev2, merged] };
  };
  const B49 = `<p><code>yard/tests/position_fold.rs</code> keeps one property ignored: "every park holds until a release". It fails on about 47% of seeds because, by contract, <code>parked</code> is a record, not a state: the dispatcher holds a park until <code>unparked</code>, and the fold does not. The test asserts the wrong invariant.</p>`;
  const D49 = ["The ignored test is rewritten to the contract and runs un-ignored, or it is deleted with a line in the PR saying why.", "No <code>#[ignore]</code> remains in <code>position_fold.rs</code>.", "If parks P1 (<a href=\"#\">#212</a>) has merged and changes who holds a park, the test follows <code>parks.md</code>."];

  const T428 = () => ({ ms: "1-holds-up",
    status: status("running", "Checking the fix from review round 1, on the Mac.", "Started 09:12"),
    rail: facts([["State", "Running"], ["Milestone", "<a href=\"#\">1-holds-up</a>"], ["PR", "<a href=\"#\">#861</a>"], ["Review", "1 round"], ["Cost", "4 jobs, $3.10"],
      ["Labels", `<span class="lb urgent">urgent</span><a href="#" class="lb free">tests</a>`], ["Threads", `<a class="lnk" href="#">#flaky-tests</a>`], ["Filed", "flywheel, 8 Dec"]], ["Changes"]),
    y: false, acts: [
      { name: "Filed", out: "by flywheel, from <a href=\"#\">#flaky-tests</a>", time: "8 Dec 22:40", mk: "filed", steps: [["r", "22:40", "Claimed on the Mac"]] },
      { name: "Build", out: "passed after 1 repair", time: "22:41 to 23:20", steps: [["r", "22:41", "Asked no questions"], ["r", "22:58", "Built 4a1e09c"],
        ["bad", "23:12", "The local check failed on 4a1e09c" + log()], ["r", "23:18", "Repaired, passed on 9d03b71"], ["r", "23:20", "Pushed 9d03b71"], ["r", "23:20", "Opened PR <a href=\"#\">#861</a>"]] },
      { name: "Review round 1", out: "1 finding, fixed", time: "23:34 to 23:41", steps: [["r", "23:34", "CI passed"],
        ["find", "23:41", { sev: "P2", file: "yard/tests/support/env.rs:41", text: "keeps <code>HOME</code> from the runner, but the ticket asks for only what the test sets.", res: "Fixed on 2c77e10, waiting on the check" }]] },
      { name: "Fix", out: "checking", time: "09:05 to now", mk: "run", cur: true, steps: [["r", "09:05", "Pushed 2c77e10"], ["run", "09:12", "Checking the fix on 2c77e10, on the Mac"]] }] });
  const B428 = `<p>Tests in <code>yard/tests</code> that start a child process pass it the runner's whole environment, and tests that make a temp dir make it under the shared <code>$TMPDIR</code>. A test then passes or fails by what the host happens to have set: <code>YARD_TOKEN</code> from a developer's shell, or a stale socket in <code>/tmp</code>. About one flaky rerun in five this week traced back to this.</p>`;
  const D428 = ["Every child a test starts gets a cleared environment plus only the variables the test names.", "Every temp dir a test makes lives under the test's own root and is removed when the test ends.", "The check refuses <code>Command::new</code> in <code>yard/tests</code> without <code>env_clear</code>."];
  const TITLE = { 49: "position_fold: the ignored park invariant contradicts the contract", 428: "Hermetic tests: child processes and temp dirs get only what the test sets" };

  // The card's inside: a header row, then the document in two zones.
  const card = (id, o = {}) => {
    const all = !!(o.open || o.all);
    const acts = o.narrow
      ? `<a class="ib" href="mock-ticket.html?t=${id}" title="Open as a page" aria-label="Open as a page">⤢</a><button class="ib" aria-label="Ticket actions">⋯</button><a class="ib" href="${o.close || "#"}" title="Close" aria-label="Close">✕</a>`
      : `<button class="ib" aria-label="Ticket actions">⋯</button>`;
    const back = o.narrow ? "" : `<a class="back" href="mock-tickets.html">${BACK}Tickets</a>`;
    let inner;
    if (id === 49 || id === 428) {
      const d = id === 49 ? T49({ parked: o.parked, all }) : T428();
      inner = `<div class="hd"><h1>${TITLE[id]}</h1>${d.status}</div>${d.rail}
<div class="bd"><div class="body">${id === 49 ? B49 : B428}</div>${done(d.y, id === 49 ? D49 : D428)}${activity(d.acts, all)}</div>`;
    } else {
      const t = o.t || { id, title: "" };
      inner = `<div class="hd"><h1>${t.title}</h1></div><div class="bd"><p class="other">Only t-428 and t-49 have a document in this mock.</p></div>`;
    }
    return `<div class="top">${back}<span class="tl"><b>t-${id}</b></span><span class="sp"></span>${acts}</div>
<div class="scroll tk"><div class="tdoc${o.narrow ? " narrow" : ""}">${inner}</div></div>`;
  };
  window.TICKET = { card };
})();
