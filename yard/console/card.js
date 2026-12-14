"use strict";
/* A card a role puts on a question, drawn in the page (console-cards.md, "Cards in the page"). Loaded before app.js, whose
   helpers (esc, mdHtml, send, toast, renderOpen, data, openTopicId) it calls only once the page runs. One function per
   field type draws the browser's own control; a note and every label are text, never Markdown, so nothing in them becomes
   a link, an image or markup. A press reads the controls and sends the button's id as `source` with `values`; a card of a
   version the page does not draw shows its text form, and the owner answers in the reply box. */
const CARD_VERSION = 1;
const CARD_BODY_MAX = 24 * 1024;   // the answer's request body, as sent (console-cards.md, Pressing a button, step 3)
const cardEdits = new Map();       // post id -> the values as the owner has left them, kept across a poll's redraw
const cardErrs = new Map();        // post id -> why the last press was not sent
const cardBusy = new Set();        // post ids whose press is out
const cardDraws = p => !!p.card && p.card.v === CARD_VERSION && Array.isArray(p.card.fields) && Array.isArray(p.card.buttons);
const cardCopy = v => JSON.parse(JSON.stringify(v == null ? {} : v));
const cardId = (pid, key, n) => `cf-${pid}-${key}${n == null ? "" : `-${n}`}`;
const cardAttrs = (pid, key, off) => `data-cfield="${esc(pid)}" data-ckey="${esc(key)}"${off ? " disabled" : ""}`;
const numAttr = (name, v) => typeof v === "number" && Number.isFinite(v) ? ` ${name}="${v}"` : "";
const strAttr = (name, v) => typeof v === "string" ? ` ${name}="${esc(v)}"` : "";

/* The six controls. Each takes the field, its value, the post's id and whether the card is read-only. */
const CARD_FIELDS = {
  note: f => `<p class="cnote">${esc(f.text)}</p>`,
  text(f, v, pid, off) {
    const id = cardId(pid, f.key), lab = `<label for="${id}">${esc(f.label)}</label>`;
    return f.lines === "many"
      ? `<div class="cfield">${lab}<textarea id="${id}" rows="3" ${cardAttrs(pid, f.key, off)}>${esc(v)}</textarea></div>`
      : `<div class="cfield">${lab}<input type="text" id="${id}" value="${esc(v)}" ${cardAttrs(pid, f.key, off)}></div>`;
  },
  number(f, v, pid, off) {
    const id = cardId(pid, f.key), shown = typeof v === "number" ? String(v) : "";
    const bounds = `${numAttr("min", f.min)}${numAttr("max", f.max)} step="${typeof f.step === "number" ? f.step : "any"}"`;
    // Both bounds make a slider, with its value written beside it.
    if (typeof f.min === "number" && typeof f.max === "number")
      return `<div class="cfield"><label for="${id}">${esc(f.label)}</label><div class="crange"><input type="range" id="${id}"${bounds} value="${esc(shown)}" ${cardAttrs(pid, f.key, off)}><output id="${id}-out" for="${id}" aria-hidden="true">${esc(shown)}</output></div></div>`;
    return `<div class="cfield"><label for="${id}">${esc(f.label)}</label><input type="number" inputmode="decimal" id="${id}"${bounds} value="${esc(shown)}" ${cardAttrs(pid, f.key, off)}></div>`;
  },
  date(f, v, pid, off) {
    const id = cardId(pid, f.key);
    return `<div class="cfield"><label for="${id}">${esc(f.label)}</label><input type="${f.time ? "datetime-local" : "date"}" id="${id}"${strAttr("min", f.min)}${strAttr("max", f.max)} value="${esc(typeof v === "string" ? v : "")}" ${cardAttrs(pid, f.key, off)}></div>`;
  },
  check(f, v, pid, off) {
    const id = cardId(pid, f.key);
    return `<div class="cfield ccheck"><input type="checkbox" id="${id}"${v === true ? " checked" : ""} ${cardAttrs(pid, f.key, off)}><label for="${id}">${esc(f.label)}</label></div>`;
  },
  pick(f, v, pid, off) {
    const opts = Array.isArray(f.options) ? f.options : [];
    if (f.many) {
      const on = Array.isArray(v) ? v : [];
      return `<fieldset class="cfield cmany"${off ? " disabled" : ""}><legend>${esc(f.label)}</legend>${opts.map((o, n) => {
        const id = cardId(pid, f.key, n);
        return `<div class="ccheck"><input type="checkbox" id="${id}" data-copt="${esc(o.value)}"${on.includes(o.value) ? " checked" : ""} ${cardAttrs(pid, f.key, off)}><label for="${id}">${esc(o.label)}</label></div>`;
      }).join("")}</fieldset>`;
    }
    const id = cardId(pid, f.key);
    return `<div class="cfield"><label for="${id}">${esc(f.label)}</label><select id="${id}" ${cardAttrs(pid, f.key, off)}><option value=""${v == null ? " selected" : ""}>Nothing chosen</option>${opts.map(o =>
      `<option value="${esc(o.value)}"${o.value === v ? " selected" : ""}>${esc(o.label)}</option>`).join("")}</select></div>`;
  }
};

/* The card under its question. live: the question the owner owes, so its controls and buttons work. ans: the answer post,
   when the question is answered: with card_answer the card reads back its values and marks the button pressed; without
   (an answer recorded in words) it shows its starting values and marks none. */
function cardHtml(p, { live, ans }) {
  const c = p.card, sent = ans && ans.card_answer && typeof ans.card_answer === "object" ? ans.card_answer : null;
  const off = !live || cardBusy.has(p.id);
  const values = sent ? sent.values || {} : live && cardEdits.has(p.id) ? cardEdits.get(p.id) : c.values || {};
  const fields = c.fields.map(f => (CARD_FIELDS[f.type] || (() => ""))(f, f.key == null ? undefined : values[f.key], p.id, off)).join("");
  const err = live && cardErrs.has(p.id) ? `<p class="cerr" role="alert">${esc(cardErrs.get(p.id))}</p>` : "";
  const buttons = c.buttons.map(b => {
    const marked = !!sent && sent.source === b.id;
    return `<button type="button" class="cbtn${b.primary ? " primary" : ""}${marked ? " chosen" : ""}" data-cpress="${esc(p.id)}" data-csource="${esc(b.id)}"${off ? " disabled" : ""}>${esc(b.label)}${marked ? `<span class="chose">Your answer</span>` : ""}</button>`;
  }).join("");
  return `<div class="qcard${live ? "" : " ro"}" role="group" aria-label="${live ? "Your answer" : "The card"}">${fields}<div class="cbtns">${buttons}</div>${err}</div>`;
}
/* A card the page does not draw: its text form, and a line sending the owner to the reply box. */
const cardOldHtml = (p, ids) => `${p.card_text ? mdHtml(p.card_text, ids, "cardtext") : ""}<p class="cardold">This card needs a newer Yard to draw it. Answer in words in the reply box.</p>`;
/* The folded answered question's chip: the label of the button pressed. */
function cardChip(p, ans) {
  const s = ans && ans.card_answer, b = s && cardDraws(p) ? p.card.buttons.find(x => x.id === s.source) : null;
  return b ? `<span class="qchip">${esc(b.label)}</span>` : "";
}

/* One control's reading, put into `values`. A ticked option keeps the options' order. */
function cardApply(card, values, el) {
  const d = el.dataset || {}, f = card.fields.find(x => x.key === d.ckey);
  if (!f) return;
  if (f.type === "text" || f.type === "date") values[f.key] = String(el.value == null ? "" : el.value);
  else if (f.type === "number") values[f.key] = String(el.value == null ? "" : el.value).trim() === "" ? null : Number(el.value);
  else if (f.type === "check") values[f.key] = !!el.checked;
  else if (f.type === "pick" && f.many) {
    const now = Array.isArray(values[f.key]) ? values[f.key] : [];
    values[f.key] = f.options.map(o => o.value).filter(v => v === d.copt ? !!el.checked : now.includes(v));
  } else if (f.type === "pick") values[f.key] = el.value ? String(el.value) : null;
}
const cardPost = pid => { const t = data[`topics/${openTopicId()}`]; return t && t.posts ? t.posts.find(x => String(x.id) === String(pid)) : null; };
/* What the controls hold now: the values kept from their input events, then each control the page can find. */
function cardRead(p) {
  const values = cardCopy(cardEdits.has(p.id) ? cardEdits.get(p.id) : p.card.values);
  for (const el of document.querySelectorAll(`[data-cfield="${p.id}"]`)) cardApply(p.card, values, el);
  return values;
}
/* An input event on a card's control (a tick box and a list send one too): keeps the value for a poll's redraw. True when it was one. */
function cardInput(el) {
  if (!el || !el.dataset || el.dataset.cfield === undefined) return false;
  const p = cardPost(el.dataset.cfield);
  if (!p || !cardDraws(p)) return true;
  const values = cardCopy(cardEdits.has(p.id) ? cardEdits.get(p.id) : p.card.values);
  cardApply(p.card, values, el);
  cardEdits.set(p.id, values);
  if (el.type === "range") { const o = document.querySelector(`#${el.id}-out`); if (o) o.textContent = el.value; }
  return true;
}
const cardWhy = (pid, text) => { cardErrs.set(pid, text); toast(text); renderOpen(false); };
/* A press: the button's id and the values. A keep-list question takes its challenge on the press; a body over 24 KB is not
   sent, and says why; a refusal shows its reason on the card. */
async function pressCard(b) {
  const p = cardPost(b.dataset.cpress), t = data[`topics/${openTopicId()}`];
  if (!p || !t || !cardDraws(p) || cardBusy.has(p.id) || b.disabled) return;
  const values = cardRead(p);
  const blank = p.card.fields.find(f => f.type === "number" && !Number.isFinite(values[f.key]));
  if (blank) { cardWhy(p.id, `Not sent: ${blank.label} needs a number.`); return; }
  const body = { source: b.dataset.csource, values };
  const size = new TextEncoder().encode(JSON.stringify(body)).length;
  if (size > CARD_BODY_MAX) {
    cardWhy(p.id, `Not sent: your answers come to ${Math.ceil(size / 1024)} KB, and a card's answer may be at most 24 KB. Shorten the longest text.`);
    return;
  }
  cardErrs.delete(p.id);
  cardEdits.set(p.id, values);
  cardBusy.add(p.id);
  renderOpen(false);
  const signed = p.id === t.id && !!t.keep_list;   // a keep-list answer is signed: the challenge is fetched on this press
  const sent = await send(`questions/${p.id}/answer`, body, "Answer sent", signed).finally(() => cardBusy.delete(p.id));
  if (sent) cardEdits.delete(p.id);
  else if (refused) cardErrs.set(p.id, `Not sent: ${refused}`);
  renderOpen(false);
}
