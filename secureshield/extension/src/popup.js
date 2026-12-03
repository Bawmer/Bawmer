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

async function loadVault() {
  const r = await api.runtime.sendMessage({ type: 'vaultFind' });
  const list = document.getElementById('logins');
  const state = document.getElementById('vaultState');
  list.replaceChildren();
  const known = ['locked', 'no_vault', 'offline', 'nosite', 'unlocked', 'premium'];
  const key = known.includes(r?.state) ? r.state : 'unavailable';
  document.getElementById('vaultShow').hidden = !['locked', 'no_vault'].includes(key);
  if (key === 'unlocked') {
    state.textContent = r.items.length ? t('vaultPick') : t('vaultNone');
  } else {
    state.textContent = t(`vault_${key}`);
  }
  for (const item of r?.items ?? []) {
    const li = document.createElement('li');
    const b = document.createElement('button');
    const title = document.createElement('div');
    title.textContent = item.title;
    const user = document.createElement('div');
    user.className = 'user';
    user.textContent = item.username;
    b.append(title, user);
    b.addEventListener('click', async () => {
      const res = await api.runtime.sendMessage({ type: 'vaultFill', entry: item.id });
      if (res?.ok) window.close();
      else state.textContent = t('vaultFillFailed');
    });
    li.append(b);
    list.append(li);
  }
}

document.getElementById('vaultShow').addEventListener('click', async () => {
  await api.runtime.sendMessage({ type: 'vaultShow' });
  document.getElementById('vaultState').textContent = t('vaultUnlockInApp');
});

async function loadTrackers() {
  const r = await api.runtime.sendMessage({ type: 'trackers' });
  if (!r) return;
  document.getElementById('trackers').textContent = t('trackersCount', [String(r.today), String(r.month)]);
  document.getElementById('trackerTop').textContent = r.top.length
    ? t('trackersTop', [r.top.map(([o, n]) => `${o} ${n}`).join(', ')])
    : '';
}

load();
loadVault();
loadTrackers();
