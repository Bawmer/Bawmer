// Phishing heuristics: a port of ss-web's heuristics.rs for offline use.
// Keep the rules and points in sync with the Rust version.

import { subdomain, toUnicode } from './url.js';

export const PHISHING = 70;
export const SUSPICIOUS = 40;

const RISKY_TLDS = new Set([
  'zip', 'mov', 'xyz', 'top', 'click', 'country', 'gq', 'tk', 'ml', 'cf', 'ga', 'work',
  'support', 'rest', 'cam', 'icu', 'sbs', 'cfd',
]);

const LURE_WORDS = [
  'login', 'log-in', 'signin', 'sign-in', 'verify', 'verification', 'account', 'secure',
  'update', 'unlock', 'wallet', 'banking', 'password', 'confirm', 'suspended', 'billing',
];

const CONFUSABLES = {
  'а': 'a', 'е': 'e', 'ё': 'e', 'о': 'o', 'р': 'p', 'с': 'c', 'у': 'y', 'х': 'x',
  'і': 'i', 'ї': 'i', 'ј': 'j', 'ѕ': 's', 'ԁ': 'd', 'ӏ': 'l', 'һ': 'h', 'к': 'k',
  'м': 'm', 'т': 't', 'в': 'b', 'н': 'h', 'ο': 'o', 'α': 'a', 'ν': 'v', 'ρ': 'p',
  'ι': 'i', 'κ': 'k', 'τ': 't', 'υ': 'u', 'ε': 'e', 'ł': 'l', 'ɡ': 'g',
  '0': 'o', '1': 'l', '3': 'e', '5': 's', '7': 't',
};

/** Fold look-alike characters and common multi-letter tricks. */
export function skeleton(label) {
  let s = '';
  for (const c of label.normalize('NFD').replace(/[̀-ͯ]/g, '')) {
    if (c === '-') continue;
    s += CONFUSABLES[c] ?? c;
  }
  return s.replaceAll('rn', 'm').replaceAll('vv', 'w').replaceAll('cl', 'd');
}

/** Levenshtein distance, giving up above `cap`. */
export function distance(a, b, cap) {
  const A = [...a], B = [...b];
  if (Math.abs(A.length - B.length) > cap) return cap + 1;
  let prev = Array.from({ length: B.length + 1 }, (_, i) => i);
  for (let i = 0; i < A.length; i++) {
    const cur = [i + 1];
    for (let j = 0; j < B.length; j++) {
      cur[j + 1] = Math.min(prev[j] + (A[i] === B[j] ? 0 : 1), prev[j + 1] + 1, cur[j] + 1);
    }
    if (Math.min(...cur) > cap) return cap + 1;
    prev = cur;
  }
  return prev[B.length];
}

function scriptsMixed(label) {
  return /[a-z]/i.test(label) && /[^\x00-\x7f]/.test(label) && /\p{L}/u.test(label.replace(/[a-z]/gi, ''));
}

/** Score a parsed target against the protected brands. */
export function assess(t, brands) {
  const a = { score: 0, reasons: [], brand: null };
  const add = (pts, why) => {
    a.score += pts;
    a.reasons.push(why);
  };
  const uniReg = toUnicode(t.registrable);
  const regLabel = uniReg.split('.')[0] ?? '';
  const regSkel = skeleton(regLabel);
  const subUni = toUnicode(subdomain(t));
  const tokens = [...subUni.split(/[.-]/), ...regLabel.split('-')]
    .filter(Boolean)
    .map(skeleton);
  tokens.push(skeleton(subUni.replaceAll('.', '')));
  for (const b of brands) {
    const name = b.name.toLowerCase();
    if (name.length < 3 || b.domains.some((d) => d.toLowerCase() === t.registrable)) continue;
    const embedded = b.domains.find((d) => {
      d = d.toLowerCase();
      return subUni === d || subUni.endsWith(`.${d}`) || subUni.includes(`${d}.`);
    });
    let hit;
    if (embedded) hit = [70, `pretends to be ${embedded} (really ${t.registrable})`];
    else if (regLabel === name) hit = [50, `uses the name "${name}" on a domain that does not belong to it`];
    else if (regSkel === name) hit = [75, `look-alike of "${name}" (${uniReg})`];
    else if (name.length >= 5 && distance(regSkel, name, 1) === 1) hit = [70, `typo of "${name}" (${uniReg})`];
    else if (tokens.includes(name) || regSkel.includes(name)) hit = [45, `mentions "${name}" but belongs to ${t.registrable}`];
    else continue;
    add(hit[0], hit[1]);
    a.brand = name;
    break;
  }
  if (t.hasUserinfo) add(35, 'hides the real host behind user@');
  if (t.isIp && t.path) add(25, 'uses a raw IP address instead of a name');
  if (!t.isIp) {
    if (t.host.split('.').some((l) => l.startsWith('xn--')) && !a.brand) {
      add(15, 'uses an internationalised (punycode) name');
    }
    if (t.unicodeHost.split('.').some(scriptsMixed)) add(25, 'mixes alphabets in one name');
    const depth = subdomain(t).split('.').filter(Boolean).length;
    if (depth >= 4) add(10, `unusually deep subdomain (${depth} levels)`);
    if (t.host.length > 50) add(10, 'unusually long host name');
    const tld = t.host.split('.').pop();
    if (RISKY_TLDS.has(tld)) add(10, `frequently abused top-level domain .${tld}`);
  }
  const hay = `${t.host} ${t.path.toLowerCase()}`;
  const lure = LURE_WORDS.find((w) => hay.includes(w));
  if (lure) {
    add(10, `credential lure word "${lure}"`);
    if (t.scheme === 'http') add(10, 'asks for credentials without HTTPS');
  }
  if (t.port && t.port !== 80 && t.port !== 443) add(5, 'non-standard port');
  return a;
}
