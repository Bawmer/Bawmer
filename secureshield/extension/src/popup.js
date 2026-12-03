const api = globalThis.browser ?? globalThis.chrome;
const t = (k, subs) => api.i18n.getMessage(k, subs) || k;
for (const el of document.querySelectorAll('[data-i18n]')) el.textContent = t(el.dataset.i18n);

function show(state) {
  const { settings, online, info, verdict, url } = state;
  const mode = document.getElementById('mode');
  mode.textContent = online ? t('modeApp') : t('modeBasic');
  mode.className = `pill ${online ? 'ok' : 'warn'}`;
  let host = '';
  if (/^https?:/.test(url)) host = new URL(url).host;
  document.getElementById('site').textContent = host || t('popupNoSite');
  const v = document.getElementById('verdict');
  if (verdict) {
    const cls = verdict.action === 'block' ? 'danger' : verdict.action === 'warn' ? 'warn' : 'ok';
    v.className = cls;
    v.textContent = t(`verdict_${verdict.action}`);
    document.getElementById('reason').textContent = verdict.reason ?? '';
    document.getElementById('trust').hidden = verdict.action === 'allow';
  } else {
    v.textContent = '';
  }
  for (const box of document.querySelectorAll('[data-opt]')) {
    box.checked = Boolean(settings[box.dataset.opt]);
  }
  document.getElementById('footer').textContent = online
    ? t('footerApp', [String(info?.blocked_24h ?? 0), info?.tier ?? ''])
    : t('footerBasic');
}

async function load() {
  show(await api.runtime.sendMessage({ type: 'popup' }));
}

for (const box of document.querySelectorAll('[data-opt]')) {
  box.addEventListener('change', async () => {
    await api.runtime.sendMessage({ type: 'settings', patch: { [box.dataset.opt]: box.checked } });
    load();
  });
}
document.getElementById('trust').addEventListener('click', async () => {
  const state = await api.runtime.sendMessage({ type: 'popup' });
  await api.runtime.sendMessage({ type: 'trust', url: state.url });
  load();
});
load();
