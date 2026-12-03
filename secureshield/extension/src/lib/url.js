// Normalised check target, the extension's counterpart of ss-web's Target.
// Offline only: the registrable domain uses a short list of multi-label
// public suffixes instead of the full Public Suffix List (the service has it).

const MULTI_SUFFIXES = new Set([
  'co.uk', 'org.uk', 'ac.uk', 'gov.uk', 'me.uk', 'ltd.uk', 'plc.uk',
  'com.au', 'net.au', 'org.au', 'co.nz', 'co.jp', 'ne.jp', 'or.jp', 'co.kr',
  'com.br', 'com.cn', 'com.tw', 'com.hk', 'com.sg', 'com.mx', 'com.ar', 'com.tr',
  'co.in', 'co.za', 'com.pl', 'co.at', 'or.at', 'gv.at', 'co.il', 'com.ua',
  'github.io', 'gitlab.io', 'blogspot.com', 'herokuapp.com', 'netlify.app',
  'vercel.app', 'pages.dev', 'workers.dev', 'azurewebsites.net', 'cloudfront.net',
  'appspot.com', 'web.app', 'firebaseapp.com', 'duckdns.org', 'ngrok.io', 'ngrok-free.app',
]);

const BASE = 36, TMIN = 1, TMAX = 26, SKEW = 38, DAMP = 700, INITIAL_BIAS = 72, INITIAL_N = 128;

function adapt(delta, numPoints, first) {
  delta = first ? Math.floor(delta / DAMP) : delta >> 1;
  delta += Math.floor(delta / numPoints);
  let k = 0;
  while (delta > ((BASE - TMIN) * TMAX) >> 1) {
    delta = Math.floor(delta / (BASE - TMIN));
    k += BASE;
  }
  return k + Math.floor(((BASE - TMIN + 1) * delta) / (delta + SKEW));
}

/** RFC 3492 decoding of one label without the `xn--` prefix (null if invalid). */
export function punycodeDecode(input) {
  const out = [];
  const b = input.lastIndexOf('-');
  for (let j = 0; j < Math.max(b, 0); j++) {
    if (input.charCodeAt(j) >= 0x80) return null;
    out.push(input.charCodeAt(j));
  }
  let n = INITIAL_N, bias = INITIAL_BIAS, i = 0;
  for (let idx = b > 0 ? b + 1 : 0; idx < input.length;) {
    const oldi = i;
    for (let w = 1, k = BASE; ; k += BASE) {
      if (idx >= input.length) return null;
      const c = input.charCodeAt(idx++);
      const digit = c - 48 < 10 ? c - 22 : c - 65 < 26 ? c - 65 : c - 97 < 26 ? c - 97 : BASE;
      if (digit >= BASE) return null;
      i += digit * w;
      const t = k <= bias ? TMIN : k >= bias + TMAX ? TMAX : k - bias;
      if (digit < t) break;
      w *= BASE - t;
      if (w > 0x7fffffff) return null;
    }
    bias = adapt(i - oldi, out.length + 1, oldi === 0);
    n += Math.floor(i / (out.length + 1));
    i %= out.length + 1;
    if (n > 0x10ffff) return null;
    out.splice(i++, 0, n);
  }
  return String.fromCodePoint(...out);
}

/** ASCII host to Unicode (labels that fail to decode stay as they are). */
export function toUnicode(host) {
  return host
    .split('.')
    .map((l) => (l.startsWith('xn--') ? punycodeDecode(l.slice(4)) ?? l : l))
    .join('.');
}

function isIp(host) {
  return /^\d{1,3}(\.\d{1,3}){3}$/.test(host) || host.includes(':');
}

/** eTLD+1 (approximation, see the module comment). */
export function registrableDomain(host) {
  if (isIp(host)) return host;
  const labels = host.split('.');
  if (labels.length <= 2) return host;
  const last2 = labels.slice(-2).join('.');
  return MULTI_SUFFIXES.has(last2) ? labels.slice(-3).join('.') : last2;
}

/**
 * Parse a URL or bare host. Returns null for addresses the shield does not
 * handle (other schemes, garbage).
 */
export function parseTarget(input) {
  if (typeof input !== 'string') return null;
  const s = input.trim();
  if (!s || s.length > 8192) return null;
  const hasScheme = /^https?:\/\//i.test(s);
  if (!hasScheme && /^[a-z][a-z0-9+.-]*:(?!\d)/i.test(s)) return null;
  let u;
  try {
    u = new URL(hasScheme ? s : `http://${s}`);
  } catch {
    return null;
  }
  let host = u.hostname.toLowerCase().replace(/\.$/, '');
  if (host.startsWith('[') && host.endsWith(']')) host = host.slice(1, -1);
  if (!host) return null;
  const bare = !hasScheme;
  let path = u.pathname + u.search;
  if (bare && path === '/') path = '';
  const ip = isIp(host);
  return {
    scheme: bare && !path ? 'dns' : u.protocol.slice(0, -1),
    host,
    unicodeHost: ip ? host : toUnicode(host),
    registrable: registrableDomain(host),
    isIp: ip,
    path,
    hasUserinfo: Boolean(u.username || u.password),
    port: u.port ? Number(u.port) : null,
  };
}

/** Labels below the registrable domain. */
export function subdomain(t) {
  if (t.isIp || t.host === t.registrable) return '';
  return t.host.slice(0, t.host.length - t.registrable.length).replace(/\.$/, '');
}

/** `host/path`, for URL-prefix lists. */
export function hostPath(t) {
  return t.host + (t.path || '/');
}
