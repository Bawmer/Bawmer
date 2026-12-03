// Link to the SecureShield app through native messaging
// (`com.secureshield.webhost`, see crates/ss-webhost). Requests carry an id;
// answers are matched by it. When the host is missing (app not installed,
// service stopped) the link reports "offline" and the extension falls back
// to its bundled lists.

export const HOST = 'com.secureshield.webhost';

export class NativeLink {
  /**
   * @param {object} runtime `chrome.runtime` / `browser.runtime`
   * @param {{timeout?: number, onState?: (online: boolean, info: object|null) => void}} opts
   */
  constructor(runtime, { timeout = 3000, onState = () => {} } = {}) {
    this.runtime = runtime;
    this.timeout = timeout;
    this.onState = onState;
    this.port = null;
    this.online = false;
    this.info = null;
    this.nextId = 1;
    this.pending = new Map();
  }

  /** Connect and say hello; resolves to whether the app answered. */
  async connect() {
    if (this.port) return this.online;
    let port;
    try {
      port = this.runtime.connectNative(HOST);
    } catch {
      this.setState(false);
      return false;
    }
    this.port = port;
    port.onMessage.addListener((msg) => {
      const p = this.pending.get(msg?.id);
      if (!p) return;
      this.pending.delete(msg.id);
      clearTimeout(p.timer);
      p.resolve(msg);
    });
    port.onDisconnect.addListener(() => {
      // Reading lastError marks it as handled (Chrome logs it otherwise).
      void this.runtime.lastError;
      this.port = null;
      for (const p of this.pending.values()) {
        clearTimeout(p.timer);
        p.reject(new Error('disconnected'));
      }
      this.pending.clear();
      this.setState(false);
    });
    try {
      const hello = await this.request({ type: 'hello' }, true);
      if (!hello.ok) throw new Error(hello.message || 'refused');
      const status = await this.request({ type: 'status' }, true).catch(() => null);
      this.setState(true, status?.ok ? status.web : null);
    } catch {
      this.disconnect();
      this.setState(false);
    }
    return this.online;
  }

  disconnect() {
    try {
      this.port?.disconnect();
    } catch {
      /* already gone */
    }
    this.port = null;
  }

  setState(online, info = null) {
    const changed = online !== this.online || JSON.stringify(info) !== JSON.stringify(this.info);
    this.online = online;
    this.info = online ? info : null;
    if (changed) this.onState(this.online, this.info);
  }

  /** Send one request; rejects when offline, on timeout or disconnect. */
  request(msg, duringConnect = false) {
    if (!this.port || (!this.online && !duringConnect)) {
      return Promise.reject(new Error('offline'));
    }
    const id = this.nextId++;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pending.delete(id);
        reject(new Error('timeout'));
      }, msg.type === 'email' ? 60000 : this.timeout);
      this.pending.set(id, { resolve, reject, timer });
      try {
        this.port.postMessage({ ...msg, id });
      } catch (e) {
        clearTimeout(timer);
        this.pending.delete(id);
        reject(e);
      }
    });
  }

  /** Refresh the status info (blocked count, tier). */
  async refresh() {
    if (!this.online) return this.connect();
    const status = await this.request({ type: 'status' }).catch(() => null);
    if (status?.ok) this.setState(true, status.web);
    return this.online;
  }
}
