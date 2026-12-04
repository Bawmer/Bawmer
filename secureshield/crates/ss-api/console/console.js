// SecureShield web console: find, lock, ring or wipe a lost phone (ADR-0017).
// Keys are derived here from the password, exactly as the apps do
// (ss-account derive_keys): master = Argon2id(password, "secureshield-account|"
// + email, m=64 MiB, t=3, p=1); auth_key = HMAC(master, "auth"),
// sync_key = HMAC(master, "sync"), cmd_key = HMAC(sync_key, "antitheft-v1").
// Only auth_key leaves the browser. Commands carry an HMAC under cmd_key that
// the phone checks; locations come back sealed with sync_key.
"use strict";
(() => {
  const $ = (id) => document.getElementById(id);
  const enc = new TextEncoder();
  let token = null, syncKey = null, cmdKey = null, authKey = null, poll = null;

  const hex = (b) => Array.from(new Uint8Array(b), (x) => x.toString(16).padStart(2, "0")).join("");
  const status = (msg, bad) => { const s = $("status"); s.textContent = msg || ""; s.className = bad ? "bad" : ""; };

  async function hmac(key, msg) {
    const k = await crypto.subtle.importKey("raw", key, { name: "HMAC", hash: "SHA-256" }, false, ["sign"]);
    return new Uint8Array(await crypto.subtle.sign("HMAC", k, typeof msg === "string" ? enc.encode(msg) : msg));
  }

  async function api(method, path, body) {
    const r = await fetch(path, {
      method,
      headers: Object.assign({ "Content-Type": "application/json" }, token ? { Authorization: "Bearer " + token } : {}),
      body: body ? JSON.stringify(body) : undefined,
    });
    const text = await r.text();
    const data = text ? JSON.parse(text) : {};
    if (!r.ok) { const e = new Error(data.message || ("error " + r.status)); e.code = data.error; e.status = r.status; throw e; }
    return data;
  }

  async function derive(email, password) {
    const master = await hashwasm.argon2id({
      password, salt: "secureshield-account|" + email, parallelism: 1, iterations: 3,
      memorySize: 65536, hashLength: 32, outputType: "binary",
    });
    const auth = hex(await hmac(master, "auth"));
    const sync = await hmac(master, "sync");
    master.fill(0);
    return { auth, sync, cmd: await hmac(sync, "antitheft-v1") };
  }

  // Sealed blob: 0x01 || nonce(12) || AES-256-GCM(ciphertext+tag), AAD "ss-sync-v1|<kind>".
  async function open(kind, b64) {
    const blob = Uint8Array.from(atob(b64), (c) => c.charCodeAt(0));
    if (blob[0] !== 1 || blob.length < 29) throw new Error("unknown format");
    const k = await crypto.subtle.importKey("raw", syncKey, "AES-GCM", false, ["decrypt"]);
    const pt = await crypto.subtle.decrypt(
      { name: "AES-GCM", iv: blob.slice(1, 13), additionalData: enc.encode("ss-sync-v1|" + kind) }, k, blob.slice(13));
    return JSON.parse(new TextDecoder().decode(pt));
  }

  async function send(dev, kind, message) {
    const nonce = hex(crypto.getRandomValues(new Uint8Array(16)));
    const issued_at = Math.floor(Date.now() / 1000);
    const mac = hex(await hmac(cmdKey, `ss-cmd-v1|${dev.id}|${kind}|${nonce}|${issued_at}|${message}`));
    await api("POST", `/v1/devices/${dev.id}/commands`, { kind, nonce, issued_at, message, mac });
    status(`${kind} sent to ${dev.name}; it runs when the phone is next online.`);
    refresh();
  }

  function el(tag, attrs, ...kids) {
    const e = document.createElement(tag);
    for (const [k, v] of Object.entries(attrs || {})) { if (k === "onclick") e.onclick = v; else e.setAttribute(k, v); }
    for (const c of kids) e.append(c);
    return e;
  }

  async function describe(c) {
    const when = new Date(c.updated_at * 1000).toLocaleString();
    if (c.kind === "locate" && c.status === "done" && c.result) {
      try {
        const loc = await open("location", c.result);
        const link = el("a", { href: `https://www.openstreetmap.org/?mlat=${loc.lat}&mlon=${loc.lon}#map=16/${loc.lat}/${loc.lon}`, target: "_blank", rel: "noopener noreferrer" }, "show on map");
        return el("span", { class: "ok" }, `located ${new Date(loc.time * 1000).toLocaleString()} (±${Math.round(loc.accuracy)} m): ${loc.lat.toFixed(5)}, ${loc.lon.toFixed(5)} — `, link);
      } catch (e) { return el("span", { class: "bad" }, "location could not be decrypted (password changed?)"); }
    }
    const label = { pending: "waiting for the phone", delivered: "delivered", done: "done", rejected: "rejected by the phone (signature check failed)", failed: "failed on the phone" }[c.status] || c.status;
    return el("span", { class: c.status === "rejected" || c.status === "failed" ? "bad" : "" }, `${c.kind}: ${label} · ${when}`);
  }

  async function refresh() {
    let me;
    try { me = await api("GET", "/v1/me"); } catch (e) { if (e.status === 401) return signOut("Session ended; sign in again."); return status(e.message, true); }
    const list = $("device-list"); list.replaceChildren();
    for (const dev of me.devices || []) {
      const res = el("div", { class: "result" });
      const actions = el("div", { class: "actions" },
        el("button", { onclick: () => send(dev, "locate", "") }, "Locate"),
        el("button", { class: "secondary", onclick: () => send(dev, "siren", "") }, "Play siren"),
        el("button", { class: "secondary", onclick: () => { const m = prompt("Message on the lock screen (optional):", "This phone is lost. Please call …") ?? null; if (m !== null) send(dev, "lock", m.slice(0, 200)); } }, "Lock"),
        el("button", { class: "danger", onclick: () => { const t = prompt(`Erase ${dev.name}? This cannot be undone. Type the device name to confirm:`); if (t === dev.name) send(dev, "wipe", ""); else if (t !== null) status("Wipe cancelled: the name did not match.", true); } }, "Wipe"));
      list.append(el("li", { class: "device" },
        el("div", { class: "row" }, el("strong", {}, dev.name), el("span", { class: "muted small" }, `${dev.platform} · last seen ${dev.last_seen_day}`)),
        dev.platform === "android" ? actions : el("p", { class: "muted small" }, "Remote actions are available on Android phones."), res));
      if (dev.platform === "android") {
        try {
          const cmds = (await api("GET", `/v1/devices/${dev.id}/commands`)).commands.slice(0, 3);
          for (const c of cmds) res.append(el("div", {}, await describe(c)));
        } catch (e) { res.append(el("div", { class: "bad" }, e.message)); }
      }
    }
  }

  function signOut(msg) {
    if (token) api("DELETE", "/v1/sessions").catch(() => {});
    token = null; syncKey = null; cmdKey = null; authKey = null; clearInterval(poll);
    $("devices").hidden = true; $("signin").hidden = false; status(msg || "");
  }

  $("login").addEventListener("submit", async (ev) => {
    ev.preventDefault();
    const btn = $("login-btn"); btn.disabled = true;
    const email = $("email").value.trim().toLowerCase();
    try {
      status("Deriving keys…");
      const k = await derive(email, $("password").value);
      status("Signing in…");
      const r = await api("POST", "/v1/console/sessions", { email, auth_key: k.auth, totp: $("totp").value.trim() || null });
      token = r.token; syncKey = k.sync; cmdKey = k.cmd; authKey = k.auth;
      $("password").value = ""; $("totp").value = "";
      $("signin").hidden = true; $("devices").hidden = false; status("");
      await refresh();
      poll = setInterval(refresh, 15000);
      setTimeout(() => signOut("Signed out after one hour."), r.expires_in * 1000);
    } catch (e) {
      if (e.code === "totp_required") { $("totp-row").hidden = false; $("totp").focus(); status(e.message); }
      else status(e.message, true);
    } finally { btn.disabled = false; }
  });
  $("signout").addEventListener("click", () => signOut("Signed out."));
  $("delete-account").addEventListener("click", async () => {
    const t = prompt("Delete your SecureShield account, devices, licence and synced data for good? Type DELETE to confirm:");
    if (t !== "DELETE") { if (t !== null) status("Not deleted: confirmation did not match.", true); return; }
    try {
      await api("DELETE", "/v1/me", { auth_key: authKey });
      token = null; signOut("Your account has been deleted.");
    } catch (e) { status(e.message, true); }
  });
})();
