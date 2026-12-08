"use strict";
/* The file viewer's sign-in: a file opened in a new tab with no session signs in with the passkey here and
   reloads, so the file shows (or downloads) without a trip through the rest of Yard. */
const go = document.querySelector("#signin"), statusLine = document.querySelector("#status");
async function post(path, body) {
  const r = await fetch(path, { method: "POST", headers: { "Content-Type": "application/json", Accept: "application/json" }, body: JSON.stringify(body) });
  const j = await r.json().catch(() => ({}));
  if (!r.ok) throw new Error(j.detail || j.error || `HTTP ${r.status}`);
  return j;
}
go.addEventListener("click", async () => {
  go.disabled = true;
  statusLine.textContent = "Waiting for the passkey…";
  try {
    if (!window.PublicKeyCredential || !PublicKeyCredential.parseRequestOptionsFromJSON) throw new Error("this browser has no passkeys here: open Yard over https");
    const options = await post("/auth/login/options", {});
    const made = await navigator.credentials.get({ publicKey: PublicKeyCredential.parseRequestOptionsFromJSON(options.publicKey) });
    await post("/auth/login", { credential: made.toJSON() });
    location.reload();
  } catch (err) {
    statusLine.textContent = `Not signed in: ${err.message}`;
    go.disabled = false;
  }
});
