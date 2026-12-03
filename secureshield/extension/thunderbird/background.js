// SecureShield Mail Shield for Thunderbird: every displayed message is sent
// (raw) to the SecureShield app through native messaging and analysed there
// (attachments scanned by the engine, links checked, sender spoofing,
// SPF/DKIM/DMARC results). Dangerous attachments can be removed from the
// message.

import { NativeLink } from './lib/native.js';
import { toBase64 } from './lib/b64.js';
import { dangerousParts } from './parts.js';

const api = globalThis.messenger ?? globalThis.browser;
const link = new NativeLink(api.runtime, { timeout: 5000 });
const results = new Map(); // message id -> mail report | {error}

async function raw(id) {
  // Thunderbird 117+: File (MV3 default); older: binary string.
  const r = await api.messages.getRaw(id, { data_format: 'BinaryString' }).catch(() => api.messages.getRaw(id));
  if (typeof r === 'string') return toBase64(Uint8Array.from(r, (c) => c.charCodeAt(0) & 0xff));
  return toBase64(new Uint8Array(await r.arrayBuffer()));
}

function badge(tabId, mail) {
  const text = !mail ? '' : mail.verdict === 'clean' ? '' : mail.verdict === 'suspicious' ? '?' : '!';
  const color = mail?.verdict === 'suspicious' ? '#f59e0b' : '#ef4444';
  api.messageDisplayAction.setBadgeText({ tabId, text }).catch(() => {});
  api.messageDisplayAction.setBadgeBackgroundColor({ tabId, color }).catch(() => {});
  const title = mail ? api.i18n.getMessage(`mailVerdict_${mail.verdict}`) : api.i18n.getMessage('mailName');
  api.messageDisplayAction.setTitle({ tabId, title }).catch(() => {});
}

async function scan(tabId, message) {
  if (!message?.id) return;
  if (!link.online) await link.connect();
  if (!link.online) {
    results.set(message.id, { error: 'offline' });
    badge(tabId, null);
    return;
  }
  const r = await link.request({ type: 'email', raw_b64: await raw(message.id) }).catch((e) => ({ ok: false, message: e.message }));
  if (!r.ok || !r.mail) {
    results.set(message.id, { error: r.message || 'failed' });
    badge(tabId, null);
    return;
  }
  results.set(message.id, r.mail);
  if (results.size > 200) results.delete(results.keys().next().value);
  badge(tabId, r.mail);
  if (r.mail.verdict === 'malicious' || r.mail.verdict === 'phishing') {
    api.notifications.create(`mail-${message.id}`, {
      type: 'basic',
      iconUrl: api.runtime.getURL('icons/128.png'),
      title: api.i18n.getMessage('mailNotifyTitle'),
      message: `${r.mail.subject}\n${r.mail.indicators[0] ?? ''}`,
    });
  }
}

api.messageDisplay.onMessageDisplayed.addListener((tab, displayed) => {
  // MV3 passes a MessageList, MV2 a single message.
  const msg = displayed?.messages ? displayed.messages[0] : displayed;
  void scan(tab.id, msg);
});

api.runtime.onMessage.addListener(async (req, sender) => {
  if (!sender.url?.startsWith(api.runtime.getURL(''))) return undefined;
  const [tab] = await api.tabs.query({ active: true, currentWindow: true });
  const msg = tab ? await api.messageDisplay.getDisplayedMessage(tab.id).catch(() => null) : null;
  if (!msg) return { none: true };
  if (req.type === 'result') return results.get(msg.id) ?? { pending: true };
  if (req.type === 'remove') {
    const mail = results.get(msg.id);
    if (!mail?.attachments) return { removed: [] };
    const atts = await api.messages.listAttachments(msg.id);
    const parts = dangerousParts(mail, atts);
    if (parts.length) await api.messages.deleteAttachments(msg.id, parts);
    return { removed: atts.filter((a) => parts.includes(a.partName)).map((a) => a.name) };
  }
  return undefined;
});

link.connect();
