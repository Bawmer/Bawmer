// Offline verdicts from the bundled basic lists + heuristics. With the
// SecureShield app running, the service's verdict is used instead (full
// signed lists, the user's categories and allow/block lists).

import { assess, PHISHING, SUSPICIOUS } from './heuristics.js';
import { hostPath, parseTarget } from './url.js';

export const CATEGORIES = ['malware', 'phishing', 'c2', 'suspicious', 'trackers', 'ads'];
const SEVERITY = { malware: 0, phishing: 1, c2: 2, suspicious: 3, trackers: 4, ads: 5 };

const DESCRIBE = {
  malware: 'spreads malware',
  phishing: 'phishing / fake website',
  c2: 'malware control server',
  trackers: 'tracker',
  ads: 'advertising',
  suspicious: 'suspicious website',
};

export function describe(category) {
  return DESCRIBE[category] ?? category;
}

/** Index the lists shipped with the extension (`lists.json`). */
export function indexLists(lists) {
  const domains = new Map();
  for (const { domain, category } of lists.domains ?? []) {
    const d = String(domain).trim().replace(/\.$/, '').toLowerCase();
    if (!d) continue;
    const cur = domains.get(d);
    if (cur === undefined || SEVERITY[category] < SEVERITY[cur]) domains.set(d, category);
  }
  const urls = (lists.urls ?? [])
    .map(({ prefix, category }) => [prefix.replace(/^https?:\/\//i, '').toLowerCase(), category])
    .map(([p, c]) => [p.includes('/') ? p : `${p}/`, c])
    .sort((a, b) => b[0].length - a[0].length);
  return { domains, urls, brands: lists.brands ?? [] };
}

/** Most specific, most severe list hit. */
export function lookup(index, t) {
  if (t.path) {
    const hp = hostPath(t);
    const u = index.urls.find(([p]) => hp.startsWith(p));
    if (u) return { category: u[1], entry: u[0] };
  }
  let best = null;
  let h = t.host;
  for (;;) {
    const c = index.domains.get(h);
    if (c !== undefined && (!best || SEVERITY[c] < SEVERITY[best.category])) {
      best = { category: c, entry: h };
    }
    const dot = h.indexOf('.');
    if (dot < 0 || t.isIp) break;
    h = h.slice(dot + 1);
  }
  return best;
}

export const DEFAULT_ACTIONS = {
  malware: 'block',
  phishing: 'block',
  c2: 'block',
  suspicious: 'warn',
  trackers: 'allow', // trackers/ads are blocked by request rules, not by page verdicts
  ads: 'allow',
};

/**
 * Verdict like the service's `web_check`:
 * `{action, category, source, reason, host, domain, score}`; null if the
 * address is not checkable.
 */
export function offlineVerdict(index, url, { actions = DEFAULT_ACTIONS, heuristics = true, trusted = [] } = {}) {
  const t = parseTarget(url);
  if (!t) return null;
  const mk = (action, category, source, reason, score = 0) => ({
    action, category, source, reason, host: t.host, domain: t.registrable, score,
  });
  if (trusted.some((d) => t.host === d || t.host.endsWith(`.${d}`))) {
    return mk('allow', null, 'user_allow', 'on your allow list');
  }
  const hit = lookup(index, t);
  if (hit) {
    return mk(actions[hit.category] ?? 'allow', hit.category, 'list', `${describe(hit.category)} (${hit.entry})`);
  }
  if (heuristics) {
    const a = assess(t, index.brands);
    const category = a.score >= PHISHING ? 'phishing' : a.score >= SUSPICIOUS ? 'suspicious' : null;
    if (category) {
      return mk(actions[category], category, 'heuristic', `${describe(category)}: ${a.reasons.join('; ')}`, a.score);
    }
  }
  return mk('allow', null, 'clean', 'no known threat');
}
