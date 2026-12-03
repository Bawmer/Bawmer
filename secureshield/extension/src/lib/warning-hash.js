// The warning page's fragment: `c=…&a=…&r=…&s=…&u=<url>`. `u` comes last and
// is either URL-encoded (our redirects) or raw (request-rule redirects,
// which cannot encode), so everything after `&u=` / `u=` is the URL.

export function parseWarningHash(hash) {
  const h = (hash ?? '').replace(/^#/, '');
  let i = h.indexOf('&u=');
  let head, raw;
  if (i >= 0) {
    head = h.slice(0, i);
    raw = h.slice(i + 3);
  } else if (h.startsWith('u=')) {
    head = '';
    raw = h.slice(2);
  } else {
    head = h;
    raw = '';
  }
  let url = raw;
  if (/^https?%3A/i.test(raw)) {
    try { url = decodeURIComponent(raw); } catch { url = raw; }
  }
  if (!/^https?:\/\//i.test(url)) url = '';
  const q = new URLSearchParams(head);
  return {
    category: q.get('c') ?? '',
    action: q.get('a') || 'block',
    reason: q.get('r') ?? '',
    via: q.get('s') ?? '',
    url,
  };
}
