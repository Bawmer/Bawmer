import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { toBase64 } from '../../src/lib/b64.js';
import { assess, distance, PHISHING, skeleton, SUSPICIOUS } from '../../src/lib/heuristics.js';
import { indexLists, lookup, offlineVerdict } from '../../src/lib/policy.js';
import { blockRules, httpsUpgradeRule, proceedRule, redirectRule, setExtensionOrigin, threatRules } from '../../src/lib/rules.js';
import { hostPath, parseTarget, punycodeDecode, registrableDomain, subdomain } from '../../src/lib/url.js';
import { parseWarningHash } from '../../src/lib/warning-hash.js';
import { dangerousParts } from '../../thunderbird/parts.js';

const web = JSON.parse(readFileSync(new URL('../../../signatures/web.json', import.meta.url)));
const brands = [
  { name: 'paypal', domains: ['paypal.com', 'paypal.me'] },
  { name: 'microsoft', domains: ['microsoft.com', 'live.com'] },
  { name: 'ab', domains: [] },
];
const score = (u) => assess(parseTarget(u), brands);

test('targets are normalised like ss-web', () => {
  const t = parseTarget('HTTPS://Login.PayPal.com.evil.co.uk./x?y=1');
  assert.equal(t.host, 'login.paypal.com.evil.co.uk');
  assert.equal(t.registrable, 'evil.co.uk');
  assert.equal(subdomain(t), 'login.paypal.com');
  assert.equal(t.path, '/x?y=1');
  assert.equal(t.scheme, 'https');
  const d = parseTarget('ads.example.com');
  assert.deepEqual([d.scheme, d.path, hostPath(d)], ['dns', '', 'ads.example.com/']);
  assert.equal(parseTarget('http://xn--pypal-4ve.com/').unicodeHost, 'pаypal.com');
  assert.equal(parseTarget('http://pаypal.com/').host, 'xn--pypal-4ve.com');
  const ip = parseTarget('http://user:pw@192.0.2.7:8080/a');
  assert.ok(ip.isIp && ip.hasUserinfo && ip.port === 8080 && ip.registrable === '192.0.2.7');
  assert.equal(parseTarget('[2001:db8::1]').host, '2001:db8::1');
  assert.equal(parseTarget('mailto:a@b.c'), null);
  assert.equal(parseTarget('javascript:alert(1)'), null);
  assert.equal(parseTarget(''), null);
  assert.equal(parseTarget('localhost:8080').host, 'localhost');
  assert.equal(registrableDomain('intranet'), 'intranet');
  assert.equal(punycodeDecode('mnchen-3ya'), 'münchen');
  assert.equal(punycodeDecode('!!'), null);
});

test('heuristics match the Rust rules', () => {
  assert.ok(score('https://www.paypal.com/signin').score < SUSPICIOUS);
  assert.ok(score('https://login.live.com/').score < SUSPICIOUS);
  assert.equal(score('https://example.org/').score, 0);
  assert.equal(score('https://about.ab.example/').brand, null);
  const a = score('https://pаypal.com/');
  assert.ok(a.score >= PHISHING && a.brand === 'paypal', JSON.stringify(a));
  assert.ok(score('https://paypa1.com/').score >= PHISHING);
  assert.ok(score('https://rnicrosoft.com/').score >= PHISHING);
  assert.ok(score('https://micros0ft.com/').score >= PHISHING);
  assert.ok(score('https://paypall.com/').score >= PHISHING);
  assert.ok(score('https://paypal.xyz/').score >= SUSPICIOUS);
  const sub = score('http://paypal.com.account-verify.example/login');
  assert.ok(sub.score >= PHISHING && sub.reasons.some((r) => r.includes('without HTTPS')));
  assert.ok(score('https://secure-paypal-login.example/').score >= SUSPICIOUS);
  assert.ok(score('http://www.google.com@192.0.2.1/x').score >= SUSPICIOUS);
  assert.ok(score('http://192.0.2.1:8081/webscr/login').score >= SUSPICIOUS);
  assert.ok(score('https://a.b.c.d.e.example.com/').score >= 10);
  assert.equal(skeleton('pаypаl'), 'paypal');
  assert.equal(skeleton('rnicr0soft'), 'microsoft');
  assert.equal(skeleton('my-bank'), 'mybank');
  assert.equal(distance('paypal', 'paypa', 2), 1);
  assert.equal(distance('paypal', 'xxxxxxxxxx', 2), 3);
});

test('offline verdicts from the bundled lists', () => {
  const idx = indexLists({ domains: web.domains, urls: web.urls, brands: web.brands });
  const v = (u, o) => offlineVerdict(idx, u, o);
  assert.deepEqual(
    [v('http://x.malware.secureshield.test/a.exe').action, v('http://x.malware.secureshield.test/').category],
    ['block', 'malware'],
  );
  assert.equal(v('http://suspicious.secureshield.test/').action, 'warn');
  assert.equal(v('https://www.google-analytics.com/').action, 'allow', 'trackers are request rules');
  assert.equal(v('https://paypa1.com/signin').source, 'heuristic');
  assert.equal(v('https://example.org/').source, 'clean');
  assert.equal(v('http://phishing.secureshield.test/', { trusted: ['secureshield.test'] }).source, 'user_allow');
  assert.equal(v('mailto:x@y'), null);
  assert.equal(v('https://paypa1.com/', { heuristics: false }).source, 'clean');
  const dup = indexLists({ domains: [{ domain: 'a.test', category: 'ads' }, { domain: 'A.test.', category: 'malware' }] });
  assert.equal(lookup(dup, parseTarget('x.a.test')).category, 'malware');
  const url = indexLists({ urls: [{ prefix: 'https://h.test/s/', category: 'suspicious' }, { prefix: 'h.test/s/phish', category: 'phishing' }] });
  assert.equal(lookup(url, parseTarget('http://h.test/s/phish.html')).category, 'phishing');
  assert.equal(lookup(url, parseTarget('h.test')), null);
});

test('request rules are valid and bounded', () => {
  const many = Array.from({ length: 2500 }, (_, i) => `t${i}.example`);
  const rules = blockRules([...many, 't1.example']);
  assert.equal(rules.length, 3);
  assert.deepEqual(rules.map((r) => r.id), [1, 2, 3]);
  assert.ok(rules.every((r) => r.condition.domainType === 'thirdParty' && !r.condition.resourceTypes.includes('main_frame')));
  setExtensionOrigin('chrome-extension://abc/');
  const th = threatRules([{ domain: 'm.test', category: 'malware' }, { domain: 'p.test', category: 'phishing' }]);
  assert.equal(th.length, 2);
  assert.equal(th[0].action.redirect.regexSubstitution, 'chrome-extension://abc/warning.html#c=malware&u=\\0');
  assert.ok(th[0].id >= 2000);
  const up = httpsUpgradeRule(['old.test']);
  const re = new RegExp(up.condition.regexFilter);
  assert.ok(re.test('http://example.com/') && re.test('http://a.b.example.com:8080/x'));
  assert.ok(!re.test('http://192.168.1.1/') && !re.test('http://intranet/') && !re.test('https://x.com/'));
  assert.deepEqual(up.condition.excludedRequestDomains, ['old.test']);
  assert.equal(httpsUpgradeRule().condition.excludedRequestDomains, undefined);
  assert.equal(proceedRule(4001, 7, 'h.test').condition.tabIds[0], 7);
  assert.equal(redirectRule(1001, ['h.test'], 'c2').priority, 2);
});

test('warning page fragment', () => {
  const ours = parseWarningHash(`#c=phishing&a=warn&r=look-alike&s=app&u=${encodeURIComponent('https://x.test/a?b=1&c=2#f')}`);
  assert.deepEqual(ours, { category: 'phishing', action: 'warn', reason: 'look-alike', via: 'app', url: 'https://x.test/a?b=1&c=2#f' });
  const rule = parseWarningHash('#c=malware&u=http://m.test/x?y=1&z=2');
  assert.deepEqual([rule.category, rule.action, rule.url], ['malware', 'block', 'http://m.test/x?y=1&z=2']);
  assert.equal(parseWarningHash('#c=x&u=javascript:alert(1)').url, '', 'only web URLs');
  assert.equal(parseWarningHash('').url, '');
  assert.equal(parseWarningHash('#u=https%3A%2F%2Fa.test%2F').url, 'https://a.test/');
});

test('base64 of large inputs', () => {
  const bytes = new Uint8Array(200_000).map((_, i) => i % 256);
  assert.equal(toBase64(bytes), Buffer.from(bytes).toString('base64'));
});

test('thunderbird removes only dangerous attachments', () => {
  const mail = { attachments: [{ name: 'invoice.pdf.exe', risky: 'double extension' }, { name: 'a.zip', threat: 'EICAR' }, { name: 'ok.pdf' }] };
  const atts = [{ name: 'invoice.pdf.exe', partName: '1.2' }, { name: 'a.zip', partName: '1.3' }, { name: 'ok.pdf', partName: '1.4' }];
  assert.deepEqual(dangerousParts(mail, atts), ['1.2', '1.3']);
});
