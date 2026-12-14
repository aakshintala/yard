// PROTOTYPE, throwaway: the cards shell the Yard place mocks share, so their sidebar is mock-mac.html's.
// The sidebar sits flat on the window base; the content is one or two cards (14px radius, hairline border, 8px gaps).
// Load it with <script src="cards-shell.js"></script> before the page's own script; it defines SHELL.
(() => {
  const QS = new URLSearchParams(location.search);
  const SYS = ["paused", "down"].includes(QS.get("sys")) ? QS.get("sys") : "running";
  const SYSW = { running: "Running", paused: "Paused", down: "Down" }[SYS], dot = `<span class="live ${SYS}"></span>`;
  const COL = { owner: "#1E5A44", surveyor: "#2F5DA8", flywheel: "#7B3FA0", switchyard: "#B5452B", coordinator: "#B4306A", design: "#8A6A00", yardd: "#66736C" };
  const NAME = r => r === "owner" ? "You" : r === "yardd" ? "Yard" : r[0].toUpperCase() + r.slice(1);
  const mk = r => `<span class="mk" style="background:${COL[r]}">${r === "yardd" ? "◆" : NAME(r)[0]}</span>`;
  // The places mock-mac.html lists, in its order.
  const PLACES = [
    { id: "general", kind: "ch", name: "general", needs: 0 },
    { id: "fiber", kind: "ch", name: "fiber", needs: 1, unread: true },
    { id: "console", kind: "ch", name: "console", needs: 0, unread: true },
    { id: "flaky-tests", kind: "ch", name: "flaky-tests", needs: 0 },
    { id: "box-install", kind: "ch", name: "box-install", needs: 0, muted: true },
    { id: "@surveyor", kind: "dm", role: "surveyor", needs: 1, live: true },
    { id: "@flywheel", kind: "dm", role: "flywheel", needs: 0, live: true, unread: true },
    { id: "@switchyard", kind: "dm", role: "switchyard", needs: 0 },
    { id: "@coordinator", kind: "dm", role: "coordinator", needs: 0, live: true },
    { id: "@design", kind: "dm", role: "design", needs: 0, live: true },
  ];
  const CSS = `
#app { display: grid; grid-template-columns: 248px minmax(0, 1fr); height: 100vh; box-sizing: border-box; padding: 8px 8px 8px 0; column-gap: 8px; background: var(--ballast); }
#app.two { grid-template-columns: 248px minmax(0, 1fr) var(--tw, 560px); }
.side { display: flex; flex-direction: column; min-height: 0; margin: -8px 0; }
.lights { height: 38px; flex: none; display: flex; gap: 8px; align-items: center; padding: 0 14px; -webkit-app-region: drag; }
.lights i { width: 12px; height: 12px; border-radius: 50%; background: #ED6A5E; } .lights i:nth-child(2) { background: #F5BF4F; } .lights i:nth-child(3) { background: #61C554; }
.brand { padding: 4px 16px 8px; display: flex; align-items: center; gap: 8px; }
.brand b { font-size: 17px; } .hl { border: 0; background: none; padding: 2px 6px; border-radius: 6px; display: flex; gap: 5px; align-items: center; color: var(--quiet); font-size: 12px; text-decoration: none; } .hl:hover { background: color-mix(in srgb, var(--ink) 6%, transparent); }
.live { width: 8px; height: 8px; border-radius: 50%; background: #2E8B57; display: inline-block; flex: none; } .live.paused { background: #D19A00; } .live.down { background: #C0392B; }
.it .run { margin-left: auto; display: flex; gap: 5px; align-items: center; color: var(--quiet); font-size: 12px; } .it.on .run { color: var(--owner-ink); }
.find { margin: 0 10px 8px; border: 1px solid var(--rule); background: var(--sheet); color: var(--quiet); border-radius: 18px; padding: 6px 14px; text-align: left; display: flex; gap: 8px; }
.find kbd { margin-left: auto; font: 12px system-ui; color: var(--quiet); }
.nav { overflow-y: auto; flex: 1; padding-bottom: 12px; scrollbar-width: none; } .nav::-webkit-scrollbar { display: none; }
.sec { color: var(--quiet); font-size: 12px; font-weight: 700; margin: 14px 16px 3px; display: flex; align-items: center; min-height: 22px; }
.sec .plus { margin-left: auto; margin-right: -6px; border: 0; background: none; color: var(--quiet); font-size: 17px; line-height: 1; width: 24px; height: 22px; border-radius: 6px; opacity: 0; } .sec:hover .plus { opacity: 1; }
.it { display: flex; align-items: center; gap: 9px; width: calc(100% - 16px); margin: 0 8px; border: 0; background: none; border-radius: 7px; padding: 4px 8px; text-align: left; min-height: 30px; color: inherit; text-decoration: none; font-size: 15px; }
.it:hover { background: color-mix(in srgb, var(--ink) 6%, transparent); }
.it.on { background: var(--owner); color: var(--owner-ink); } .it.on .h { color: var(--owner-ink); }
.it .h { width: 18px; text-align: center; color: var(--quiet); font-weight: 700; } .it span.n { flex: 1; min-width: 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.it.unread span.n { font-weight: 700; } .it.muted { color: var(--quiet); }
.badge { background: var(--lamp); color: #1c1c1c; border-radius: 9px; padding: 0 6px; font-size: 12px; font-weight: 700; min-width: 20px; text-align: center; }
.it.needs .h { color: #9a7400; }
.mk { width: 20px; height: 20px; border-radius: 5px; color: #fff; display: inline-grid; place-items: center; font-size: 11px; font-weight: 700; flex: none; }
.sb-mk { position: relative; } .sb-mk .dotp { position: absolute; right: -2px; bottom: -2px; width: 8px; height: 8px; border-radius: 50%; background: #2E8B57; border: 2px solid var(--ballast); }
/* the content card */
.pane { background: var(--sheet); display: flex; flex-direction: column; min-width: 0; min-height: 0; position: relative; border: 1px solid rgba(0,0,0,.1); border-radius: 14px; overflow: hidden; }
.top { height: 52px; flex: none; display: flex; align-items: center; gap: 10px; padding: 0 18px; position: relative; z-index: 2; background: var(--sheet); transition: box-shadow .15s; }
.top.scrolled { box-shadow: 0 1px 0 rgba(0,0,0,.1); }
.top .tl { display: flex; align-items: baseline; gap: 10px; flex: none; min-width: 0; } .top .tl b { font-size: 17px; } .top .tl small { color: var(--quiet); font-size: 13px; white-space: nowrap; }
.ib { border: 0; background: none; border-radius: 7px; min-width: 30px; height: 30px; color: var(--quiet); font-size: 18px; text-decoration: none; display: inline-grid; place-items: center; } .ib:hover { background: var(--ballast); color: var(--ink); }
.sp { flex: 1; }
.scroll { flex: 1; overflow-y: auto; min-height: 0; scrollbar-width: none; } .scroll::-webkit-scrollbar { display: none; }
/* capsules: filter fields and filter buttons */
.pill { border: 1px solid var(--rule); background: var(--card); border-radius: 999px; padding: 3px 12px; font-size: 13px; color: var(--quiet); white-space: nowrap; display: inline-flex; align-items: center; gap: 6px; }
.pill:hover { color: var(--ink); }
.cap-in { border: 1px solid var(--rule); background: var(--card); border-radius: 999px; padding: 3px 14px; font-size: 13px; color: var(--quiet); white-space: nowrap; }
.seg { display: inline-flex; border: 1px solid var(--rule); border-radius: 999px; padding: 2px; font-size: 13px; background: var(--card); } .seg a { padding: 1px 11px; color: var(--quiet); cursor: pointer; border-radius: 999px; } .seg a.on { background: var(--owner); color: var(--owner-ink); font-weight: 700; }
`;
  document.head.insertAdjacentHTML("beforeend", `<style>${CSS}</style>`);
  const go = { tickets: "mock-tickets.html", system: "mock-fuel.html", reports: "mock-reports.html" };
  const side = on => {
    const it = p => `<a class="it${p.unread ? " unread" : ""}${p.muted ? " muted" : ""}${p.needs ? " needs" : ""}" href="mock-mac.html">
      ${p.kind === "ch" ? `<span class="h">#</span>` : `<span class="sb-mk">${mk(p.role)}${p.live ? '<i class="dotp"></i>' : ""}</span>`}
      <span class="n">${p.kind === "ch" ? p.name : NAME(p.role)}</span>${p.needs ? `<span class="badge num">${p.needs}</span>` : ""}</a>`;
    const yd = (k, h, n, extra = "") => `<a class="it${on === k ? " on" : ""}" href="${go[k]}"><span class="h">${h}</span><span class="n">${n}</span>${extra}</a>`;
    return `<nav class="side"><div class="lights"><i></i><i></i><i></i></div>
    <div class="brand"><b>Yard</b><a class="hl" href="${go.system}" title="System: ${SYSW}" aria-label="System: ${SYSW}">${dot}${SYS === "running" ? "" : `<span>${SYSW}</span>`}</a></div>
    <button class="find">⌕ Search<kbd>⌘K</kbd></button>
    <div class="nav">
      <a class="it needs" href="mock-mac.html?inbox=1"><span class="h">!</span><span class="n">Inbox</span><span class="badge num">${PLACES.reduce((a, p) => a + p.needs, 0)}</span></a>
      <div class="sec">Channels<button class="plus" title="New channel" aria-label="New channel">+</button></div>${PLACES.filter(p => p.kind === "ch").map(it).join("")}
      <div class="sec">Direct</div>${PLACES.filter(p => p.kind === "dm").map(it).join("")}
      <div class="sec">Yard</div>${yd("tickets", "▤", "Tickets", '<span class="badge num" style="background:none;color:inherit">132</span>')}${yd("system", "◎", "System", SYS === "running" ? "" : `<span class="run">${dot}${SYSW}</span>`)}${yd("reports", "▥", "Reports")}
    </div></nav>`;
  };
  // A card's header row gets a hairline once its card scrolls.
  const shadow = () => document.querySelectorAll(".scroll").forEach(s => s.onscroll = () => s.previousElementSibling?.classList.toggle("scrolled", s.scrollTop > 0));
  window.SHELL = { side, shadow, QS, SYS, SYSW, COL, NAME, mk };
})();
