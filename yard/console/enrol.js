"use strict";
/* The enrol page: trades a one-time code from `yard owner enroll` for a passkey on this device.
   yardd keeps the passkey's public key; the private key never leaves the device. */
const form = document.querySelector("#enrol"), statusLine = document.querySelector("#status");
async function post(path, body) {
  const r = await fetch(path, { method: "POST", headers: { "Content-Type": "application/json", Accept: "application/json" }, body: JSON.stringify(body) });
  const j = await r.json().catch(() => ({}));
  if (!r.ok) throw new Error(j.error || `HTTP ${r.status}`);
  return j;
}
form.addEventListener("submit", async e => {
  e.preventDefault();
  const go = document.querySelector("#go"), code = document.querySelector("#code").value;
  go.disabled = true;
  statusLine.textContent = "Waiting for the passkey…";
  try {
    if (!window.PublicKeyCredential || !PublicKeyCredential.parseCreationOptionsFromJSON) throw new Error("this browser has no passkeys here: open the console over https");
    const options = await post("auth/enrol/options", { code });
    const made = await navigator.credentials.create({ publicKey: PublicKeyCredential.parseCreationOptionsFromJSON(options.publicKey) });
    const done = await post("auth/enrol", { code, credential: made.toJSON() });
    statusLine.textContent = `${done.text}. The console now asks for it on every write.`;
    form.reset();
  } catch (err) {
    statusLine.textContent = `Not registered: ${err.message}`;
  } finally { go.disabled = false; }
});
