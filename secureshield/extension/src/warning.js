// Warning page: shown instead of a blocked or suspicious page.
import { parseWarningHash } from './lib/warning-hash.js';

const api = globalThis.browser ?? globalThis.chrome;
const t = (k, subs) => api.i18n.getMessage(k, subs) || k;

for (const el of document.querySelectorAll('[data-i18n]')) el.textContent = t(el.dataset.i18n);

const p = parseWarningHash(location.hash);

async function render() {
  let { category, action, reason, url, via } = p;
  if (!reason && url) {
    // Reached through a request rule: ask the background for the details.
    const v = await api.runtime.sendMessage({ type: 'explain', url }).catch(() => null);
    if (v) ({ reason, via } = { reason: v.reason, via: v.via });
    category ||= v?.category ?? '';
    action = v?.action ?? action;
  }
  const blocked = action !== 'warn';
  const key = `cat_${category || 'suspicious'}`;
  document.getElementById('title').textContent = blocked ? t('warnTitleBlocked') : t('warnTitleWarn');
  const badge = document.getElementById('badge');
  badge.textContent = t(key);
  badge.className = `pill ${blocked ? 'danger' : 'warn'}`;
  let host = '';
  try { host = new URL(url).host; } catch { host = url; }
  document.getElementById('host').textContent = host;
  document.getElementById('reason').textContent = reason || t(`${key}_help`);
  document.getElementById('url').textContent = url;
  document.getElementById('via').textContent = via === 'app' ? t('viaApp') : t('viaOffline');
  document.title = `SecureShield — ${host}`;
  document.getElementById('proceed-warn').hidden = blocked;
  document.getElementById('proceed-block').hidden = !blocked;
}

async function proceed() {
  await api.runtime.sendMessage({ type: 'proceed', url: p.url });
}

document.getElementById('leave').addEventListener('click', () => api.runtime.sendMessage({ type: 'leave' }));
document.getElementById('proceed-warn').addEventListener('click', proceed);
document.getElementById('proceed-anyway').addEventListener('click', proceed);
document.getElementById('understand').addEventListener('change', (e) => {
  document.getElementById('proceed-anyway').disabled = !e.target.checked;
});
// A second warning in the same tab only changes the fragment.
window.addEventListener('hashchange', () => location.reload());
render();
