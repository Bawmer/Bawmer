const api = globalThis.messenger ?? globalThis.browser;
const t = (k, s) => api.i18n.getMessage(k, s) || k;
for (const el of document.querySelectorAll('[data-i18n]')) el.textContent = t(el.dataset.i18n);

function list(title, items) {
  if (!items.length) return;
  const h = document.createElement('h3');
  h.textContent = title;
  const ul = document.createElement('ul');
  for (const [text, cls] of items) {
    const li = document.createElement('li');
    li.textContent = text;
    if (cls) li.className = cls;
    ul.append(li);
  }
  document.getElementById('body').append(h, ul);
}

async function load() {
  const r = await api.runtime.sendMessage({ type: 'result' });
  const v = document.getElementById('verdict');
  if (r?.pending) {
    v.textContent = t('mailPending');
    setTimeout(load, 700);
    return;
  }
  if (!r || r.none || r.error) {
    v.textContent = t('mailName');
    document.getElementById('note').textContent = r?.error === 'offline' ? t('mailOffline') : r?.error ?? '';
    return;
  }
  v.textContent = t(`mailVerdict_${r.verdict}`);
  v.className = r.verdict === 'clean' ? 'ok' : r.verdict === 'suspicious' ? 'warn' : 'danger';
  list(t('mailIndicators'), r.indicators.map((i) => [i]));
  list(t('mailAttachments'), r.attachments.map((a) => [
    `${a.name}${a.threat ? ` — ${a.threat}` : ''}${a.risky ? ` — ${a.risky}` : ''}`,
    a.threat || a.risky ? 'danger' : '',
  ]));
  list(t('mailLinks'), r.links.filter((l) => l.action !== 'allow').map((l) => [`${l.url} — ${l.reason}`, 'danger']));
  document.getElementById('remove').hidden = !r.attachments.some((a) => a.threat || a.risky);
}

document.getElementById('remove').addEventListener('click', async () => {
  const r = await api.runtime.sendMessage({ type: 'remove' });
  document.getElementById('note').textContent = t('mailRemoved', [r.removed.join(', ') || '-']);
  document.getElementById('remove').hidden = true;
});
load();
