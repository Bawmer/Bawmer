// Warning page: shown instead of a blocked or suspicious page.
import { parseWarningHash } from './lib/warning-hash.js';

const api = globalThis.browser ?? globalThis.chrome;
const t = (k, subs) => api.i18n.getMessage(k, subs) || k;

for (const el of document.querySelectorAll('[data-i18n]')) el.textContent = t(el.dataset.i18n);

const p = parseWarningHash(location.hash);
// The page is web-accessible (request rules can only redirect to such
// pages), so any site can open or frame it with a fragment of its choice.
// Only the address is taken from the fragment; category, verdict and reason
// come from the background, and the page refuses to work inside a frame
// (clickjacking "continue anyway"). Audit B-01.
const framed = window.top !== window;

async function render() {
  if (framed) {
    document.body.textContent = '';
    return;
  }
  const { url } = p;
  const v = url ? await api.runtime.sendMessage({ type: 'explain', url }).catch(() => null) : null;
  if (url && v && v.action === 'allow') {
    location.replace(url); // nothing to warn about (stale or forged warning)
    return;
  }
  const category = v?.category ?? '';
  const action = v?.action ?? 'block';
  const reason = v?.reason ?? '';
  const via = v?.via ?? '';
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

async function proceed(e) {
  const confirmed = e?.currentTarget?.id === 'proceed-anyway' && document.getElementById('understand').checked;
  await api.runtime.sendMessage({ type: 'proceed', url: p.url, confirmed });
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
