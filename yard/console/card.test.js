"use strict";
/* A question's card drawn in the page and answered there (console-cards.md, Cards in the page): card.js, through app.js.
   app.test.js runs these on its stub page; it passes its harness in. */
module.exports = ({ test, boot, liveAt, live, fixture, settle, tick, down, assert }) => {
/* The thread as last drawn: a poll's redraw writes #posts alone, which the stub keeps apart from #thread. */
const drawn = page => page.el("#posts").innerHTML || page.el("#thread").innerHTML;
const card45 = () => fixture("threads/45.json").posts[0];
const drawCard = (page, p, opt) => page.run(`cardHtml(${JSON.stringify(p)}, ${JSON.stringify(opt)})`);
const withField = (f, v) => ({ ...card45(), id: 5, card: { v: 1, fields: [f], buttons: [{ id: "go", label: "Go", says: "Go" }], values: f.key ? { [f.key]: v } : {} } });
/* A control the page drew, as an event's target: its tag, type and data attributes. */
const control = (page, html, id, set = {}) => {
  const m = new RegExp(`<(input|textarea|select)([^>]*) id="${id}"([^>]*)>`).exec(html);
  assert.ok(m, `no control ${id}`);
  const attr = n => (new RegExp(` ${n}="([^"]*)"`).exec(m[2] + m[3]) || [])[1];
  const dataset = { cfield: attr("data-cfield"), ckey: attr("data-ckey"), ...(attr("data-copt") !== undefined ? { copt: attr("data-copt") } : {}) };
  return { tagName: m[1].toUpperCase(), type: attr("type") || m[1], id, dataset, value: attr("value") || "", checked: / checked/.test(m[2] + m[3]), ...set };
};

test("each of the six field types draws the browser's own control, with each of its optional keys", async () => {
  const page = boot({ fixtures: true, fetch: down });
  await tick();
  const one = (f, v) => drawCard(page, withField(f, v), { live: true });
  assert.match(one({ type: "note", text: "Read this first." }), /<p class="cnote">Read this first\.<\/p>/);
  // text: one line by default and with lines: one; a box of lines with lines: many.
  for (const lines of [undefined, "one"]) assert.match(one({ key: "r", type: "text", label: "Reason", lines }, "now"), /<label for="cf-5-r">Reason<\/label><input type="text" id="cf-5-r" value="now" data-cfield="5" data-ckey="r">/);
  assert.match(one({ key: "r", type: "text", label: "Reason", lines: "many" }, "a\nb"), /<label for="cf-5-r">Reason<\/label><textarea id="cf-5-r" rows="3" data-cfield="5" data-ckey="r">a\nb<\/textarea>/);
  // number: a number box with no bound, one bound and a step; a slider, its value beside it, with both bounds.
  assert.match(one({ key: "n", type: "number", label: "N" }, 3), /<input type="number" inputmode="decimal" id="cf-5-n" step="any" value="3"/);
  assert.match(one({ key: "n", type: "number", label: "N", min: 0, step: 5 }, 15), /<input type="number" inputmode="decimal" id="cf-5-n" min="0" step="5" value="15"/);
  assert.match(one({ key: "n", type: "number", label: "N", max: 9.5 }, 2), /<input type="number" inputmode="decimal" id="cf-5-n" max="9\.5" step="any" value="2"/);
  assert.match(one({ key: "n", type: "number", label: "N", min: 0, max: 8, step: 1 }, 2), /<label for="cf-5-n">N<\/label><div class="crange"><input type="range" id="cf-5-n" min="0" max="8" step="1" value="2" data-cfield="5" data-ckey="n"><output id="cf-5-n-out" for="cf-5-n" aria-hidden="true">2<\/output>/);
  assert.match(one({ key: "n", type: "number", label: "N", min: 0, max: 8 }, 2), /<input type="range" id="cf-5-n" min="0" max="8" step="any" value="2"/);
  // date: a day, bounded or not; with time, a day and a time.
  assert.match(one({ key: "d", type: "date", label: "Day" }, "2026-12-17"), /<label for="cf-5-d">Day<\/label><input type="date" id="cf-5-d" value="2026-12-17"/);
  assert.match(one({ key: "d", type: "date", label: "Day", min: "2026-12-14", max: "2026-12-31" }, "2026-12-17"), /<input type="date" id="cf-5-d" min="2026-12-14" max="2026-12-31" value="2026-12-17"/);
  assert.match(one({ key: "d", type: "date", label: "Start", time: true, min: "2026-12-14T00:00" }, "2026-12-17T22:00"), /<input type="datetime-local" id="cf-5-d" min="2026-12-14T00:00" value="2026-12-17T22:00"/);
  // check: ticked or not, its label after the box.
  assert.match(one({ key: "c", type: "check", label: "Drain" }, true), /<input type="checkbox" id="cf-5-c" checked data-cfield="5" data-ckey="c"><label for="cf-5-c">Drain<\/label>/);
  assert.match(one({ key: "c", type: "check", label: "Drain" }, false), /<input type="checkbox" id="cf-5-c" data-cfield/);
  // pick: one from a list, with nothing chosen as its first row; many, a tick box per option under a legend.
  const opts = [{ label: "The box", value: "box" }, { label: "The Mac", value: "mac" }];
  assert.match(one({ key: "p", type: "pick", label: "First", options: opts }, null), /<label for="cf-5-p">First<\/label><select id="cf-5-p" data-cfield="5" data-ckey="p"><option value="" selected>Nothing chosen<\/option><option value="box">The box<\/option><option value="mac">The Mac<\/option><\/select>/);
  assert.match(one({ key: "p", type: "pick", label: "First", options: opts }, "mac"), /<option value="">Nothing chosen<\/option><option value="box">The box<\/option><option value="mac" selected>The Mac<\/option>/);
  assert.match(one({ key: "p", type: "pick", label: "Hosts", options: opts, many: true }, ["mac"]), /<fieldset class="cfield cmany"><legend>Hosts<\/legend><div class="ccheck"><input type="checkbox" id="cf-5-p-0" data-copt="box" data-cfield="5" data-ckey="p"><label for="cf-5-p-0">The box<\/label><\/div><div class="ccheck"><input type="checkbox" id="cf-5-p-1" data-copt="mac" checked data-cfield="5" data-ckey="p"><label for="cf-5-p-1">The Mac<\/label><\/div><\/fieldset>/);
  // The buttons: each a real button, the primary one marked as such.
  assert.match(one({ type: "note", text: "x" }), /<div class="cbtns"><button type="button" class="cbtn" data-cpress="5" data-csource="go">Go<\/button><\/div>/);
});

test("the fixture card draws every field in order, each input named by its label, and no option button", async () => {
  const page = await liveAt("#needs/topic/45", []);
  const html = drawn(page);
  assert.match(html, /<section class="question owed"/);
  assert.doesNotMatch(html, /data-pick|class="cardtext/, "the card, not its text form");
  const ids = [...html.matchAll(/<(?:input|textarea|select)[^>]* id="(cf-[^"]+)"/g)].map(m => m[1]);
  assert.deepEqual(ids, ["cf-45-reason", "cf-45-keep", "cf-45-lanes", "cf-45-wait", "cf-45-day", "cf-45-start", "cf-45-drain", "cf-45-first", "cf-45-hosts-0", "cf-45-hosts-1", "cf-45-hosts-2"]);
  for (const id of ids) assert.match(html, new RegExp(`<label for="${id}">[^<]+</label>`), `${id} has a label`);
  assert.deepEqual([...html.matchAll(/data-csource="([^"]+)"/g)].map(m => m[1]), ["go", "later", "skip"]);
  assert.match(html, /class="cbtn primary" data-cpress="45" data-csource="go">Schedule it</);
  assert.doesNotMatch(html.split('class="qcard"')[1], / disabled/, "the owed card's controls work");
});

test("a press sends the button as source and the values as the owner left them; a keep-list card takes the challenge on that press; a redraw keeps the values", async () => {
  const posts = [];
  const page = await liveAt("#needs/topic/45", posts);
  const html = () => drawn(page);
  page.input(control(page, html(), "cf-45-reason", { value: "kernel <b>update</b>" }));
  page.input(control(page, html(), "cf-45-lanes", { value: "5" }));
  page.input(control(page, html(), "cf-45-wait", { value: "20" }));
  page.input(control(page, html(), "cf-45-drain", { checked: false }));
  page.input(control(page, html(), "cf-45-first", { value: "mac" }));
  page.input(control(page, html(), "cf-45-hosts-2", { checked: true }));
  page.input(control(page, html(), "cf-45-hosts-0", { checked: false }));
  page.run("renderOpen(false)");
  assert.match(html(), /id="cf-45-reason" value="kernel &lt;b&gt;update&lt;\/b&gt;"/, "a redraw keeps what was typed");
  assert.match(html(), /<option value="mac" selected>/);
  assert.match(html(), /id="cf-45-hosts-0" data-copt="box" data-cfield/, "unticked stays unticked");
  await page.click({ dataset: { cpress: "45", csource: "go" }, disabled: false });
  await settle();
  const values = { reason: "kernel <b>update</b>", keep: "", lanes: 5, wait: 20, day: "2026-12-17", start: "2026-12-17T22:00", drain: false, first: "mac", hosts: ["mac", "phone"] };
  assert.deepEqual(posts, [["auth/challenge", "/api/questions/45/answer", false], ["api/questions/45/answer", { source: "go", values }, true]]);
  // Without keep_list the answer goes on the session alone, with the starting values when nothing was changed.
  const plain = [];
  const p2 = await liveAt("#needs/topic/45", plain);
  p2.run('data["topics/45"].keep_list = false');
  await p2.click({ dataset: { cpress: "45", csource: "skip" }, disabled: false });
  assert.deepEqual(plain, [["api/questions/45/answer", { source: "skip", values: card45().card.values }, false]]);
});

test("a refused press shows yardd's reason on the card; a body over 24 KB is not sent and says why; an emptied number is not sent", async () => {
  const posts = [];
  const refuse = async (url, opt) => /questions\/45\/answer$/.test(String(url)) && opt && opt.method === "POST"
    ? (posts.push(JSON.parse(opt.body)), { ok: false, status: 400, json: async () => ({ ok: false, error: "bad_request", detail: "field `lanes`: 9 is above max 8" }) })
    : live([])(url, opt);
  const page = boot({ fixtures: false, fetch: refuse, hash: "#needs/topic/45", wide: true });
  await settle();
  page.run('data["topics/45"].keep_list = false');
  await page.click({ dataset: { cpress: "45", csource: "go" }, disabled: false });
  assert.equal(posts.length, 1);
  assert.match(drawn(page), /<p class="cerr" role="alert">Not sent: field `lanes`: 9 is above max 8<\/p>/);
  assert.doesNotMatch(drawn(page).split('class="qcard"')[1], / disabled/, "the card can be pressed again");
  // 24 KB: counted before anything goes, the challenge included.
  const sent = [];
  const big = await liveAt("#needs/topic/45", sent);
  big.input(control(big, drawn(big), "cf-45-keep", { value: "é".repeat(12300) }));
  await big.click({ dataset: { cpress: "45", csource: "go" }, disabled: false });
  assert.deepEqual(sent, [], "nothing is sent, not even the challenge");
  assert.match(drawn(big), /<p class="cerr" role="alert">Not sent: your answers come to 25 KB, and a card&#39;s answer may be at most 24 KB\. Shorten the longest text\.<\/p>/);
  assert.match(big.el("#toast").textContent, /at most 24 KB/);
  big.input(control(big, drawn(big), "cf-45-keep", { value: "short" }));
  big.input(control(big, drawn(big), "cf-45-wait", { value: "" }));
  await big.click({ dataset: { cpress: "45", csource: "go" }, disabled: false });
  assert.deepEqual(sent, []);
  assert.match(drawn(big), /Not sent: Minutes to wait for running jobs needs a number\./);
});

test("an answered card is read-only with the values sent and the pressed button marked; one answered in words keeps its starting values and marks none", async () => {
  const page = boot({ fixtures: true, fetch: down });
  await tick();
  const t = fixture("threads/40.json"), [q, a] = t.posts;
  const draw = (posts, unfold = true) => { page.run(unfold ? "state.unfolded.add(40)" : "state.unfolded.delete(40)"); return page.run(`questionHtml(${JSON.stringify(q)}, ${JSON.stringify(t)}, { thread: ${JSON.stringify(t)}, posts: ${JSON.stringify(posts)}, ids: new Set() })`); };
  const html = draw(t.posts), qc = html.split('class="qcard ro"')[1];
  assert.ok(qc, "drawn read-only");
  assert.match(qc, /<input type="date" id="cf-40-day" value="2026-12-10" data-cfield="40" data-ckey="day" disabled>/);
  assert.match(qc, /<fieldset class="cfield cmany" disabled>/);
  assert.match(qc, /id="cf-40-hosts-0" data-copt="box" checked/);
  assert.match(qc, /id="cf-40-hosts-1" data-copt="mac" data-cfield/, "the Mac, unticked when sent");
  assert.match(qc, /<textarea id="cf-40-note" rows="3" data-cfield="40" data-ckey="note" disabled>the review lane on t-231<\/textarea>/);
  assert.match(qc, /<button type="button" class="cbtn primary chosen" data-cpress="40" data-csource="go" disabled>Schedule it<span class="chose">Your answer<\/span><\/button>/);
  assert.match(qc, /<button type="button" class="cbtn" data-cpress="40" data-csource="skip" disabled>Not this week<\/button>/);
  assert.match(draw(t.posts, false), /<span class="qchip">Schedule it<\/span>/, "folded, the chip names the button");
  // Recorded from a session (yard answer --owner-said): no card_answer.
  const words = draw([q, { ...a, card_answer: null, text: "Thursday is fine" }]), wc = words.split('class="qcard ro"')[1];
  assert.match(wc, /id="cf-40-hosts-1" data-copt="mac" checked/, "the starting values");
  assert.match(wc, /<textarea id="cf-40-note"[^>]*disabled><\/textarea>/);
  assert.doesNotMatch(wc, /chosen|Your answer/, "no button marked");
  assert.doesNotMatch(draw([q, { ...a, card_answer: null }], false), /qchip/);
});

test("a card of another version shows its text form, says it needs a newer Yard, and the reply box stays", async () => {
  const page = await liveAt("#needs/topic/45", []);
  page.run('data["topics/45"].posts[0].card.v = 2; renderOpen(true)');
  const html = drawn(page);
  assert.match(html, /<div class="cardtext md"><p>Both machines have updates waiting\.[^]*\[Schedule it\] \[Ask me next week\] \[Not this month\]/);
  assert.match(html, /<p class="cardold">This card needs a newer Yard to draw it\. Answer in words in the reply box\.<\/p>/);
  assert.doesNotMatch(html, /data-cfield|data-cpress/);
  assert.match(html, /id="reply-text"/);
});

test("a note, a label, an option and a button holding <img>, <script> and a Markdown link draw no link and no markup", async () => {
  const page = boot({ fixtures: true, fetch: down });
  await tick();
  const bad = `<img src="https://far.example/i.png"> <script src="https://far.example/s.js"></script> [run](https://far.example/l) ![i](https://far.example/m.png)`;
  const p = { ...card45(), id: 6, card: { v: 1, fields: [{ type: "note", text: bad }, { key: "t", type: "text", label: bad }, { key: "n", type: "number", label: bad, min: 0, max: 2 },
    { key: "d", type: "date", label: bad }, { key: "c", type: "check", label: bad }, { key: "p", type: "pick", label: bad, options: [{ label: bad, value: "a" }, { label: bad, value: "b" }] },
    { key: "m", type: "pick", label: bad, many: true, options: [{ label: bad, value: "a" }, { label: bad, value: "b" }] }],
    buttons: [{ id: "go", label: bad, says: "Go" }], values: { t: bad, n: 1, d: "2026-12-17", c: false, p: null, m: [] } } };
  for (const live of [true, false]) {
    const html = drawCard(page, p, { live });
    assert.doesNotMatch(html, /<img|<script|<a |href="|src="/, "nothing that loads or links");
    assert.match(html, /<p class="cnote">&lt;img src=&quot;https:\/\/far\.example\/i\.png&quot;&gt; &lt;script[^<]*\[run\]\(https:\/\/far\.example\/l\)/);
  }
});
};
