import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { test } from 'node:test';
import { execFileSync } from 'node:child_process';

const out = join(tmpdir(), `ss-ext-build-${process.pid}`);
execFileSync(process.execPath, [new URL('../../build.mjs', import.meta.url).pathname, '--out', out]);
const json = (p) => JSON.parse(readFileSync(join(out, p), 'utf8'));

test('manifests per browser', () => {
  const c = json('chrome/manifest.json');
  const f = json('firefox/manifest.json');
  const t = json('thunderbird/manifest.json');
  assert.equal(c.manifest_version, 3);
  assert.equal(c.background.service_worker, 'background.js');
  assert.ok(c.key && !f.key);
  assert.deepEqual(f.background.scripts, ['background.js']);
  assert.equal(f.browser_specific_settings.gecko.id, 'webshield@secureshield.test');
  assert.equal(t.browser_specific_settings.gecko.id, 'mailshield@secureshield.test');
  assert.ok(c.permissions.includes('nativeMessaging') && t.permissions.includes('nativeMessaging'));
  assert.match(c.version, /^\d+\.\d+\.\d+$/);
});

test('chrome key gives the pinned extension id', async () => {
  const { createHash } = await import('node:crypto');
  const der = Buffer.from(json('chrome/manifest.json').key, 'base64');
  const id = [...createHash('sha256').update(der).digest('hex').slice(0, 32)]
    .map((c) => String.fromCharCode(97 + parseInt(c, 16))).join('');
  const host = readFileSync(new URL('../../../crates/ss-webhost/src/main.rs', import.meta.url), 'utf8');
  assert.ok(host.includes(`CHROME_ID: &str = "${id}"`), id);
});

test('every referenced file and message exists', () => {
  for (const target of ['chrome', 'firefox']) {
    const m = json(`${target}/manifest.json`);
    for (const r of m.declarative_net_request.rule_resources) assert.ok(existsSync(join(out, target, r.path)));
    for (const p of ['lists.json', 'warning.html', 'popup.html', 'content/antifp.js', 'background.js']) {
      assert.ok(existsSync(join(out, target, p)), p);
    }
  }
  for (const p of ['background.js', 'parts.js', 'popup.html', 'lib/native.js', 'lib/b64.js']) {
    assert.ok(existsSync(join(out, 'thunderbird', p)), p);
  }
  const en = json('chrome/_locales/en/messages.json');
  const de = json('chrome/_locales/de/messages.json');
  assert.deepEqual(Object.keys(en).sort(), Object.keys(de).sort());
  const src = ['background.js', 'warning.js', 'warning.html', 'popup.js', 'popup.html']
    .map((p) => readFileSync(join(out, 'chrome', p), 'utf8'))
    .concat(['background.js', 'popup.js', 'popup.html'].map((p) => readFileSync(join(out, 'thunderbird', p), 'utf8')))
    .join('\n');
  const used = [...src.matchAll(/(?:getMessage\(|\bt\(|data-i18n=)['"`]([A-Za-z_]+)/g)].map((m) => m[1]);
  for (const k of used) {
    if (/^(cat_|verdict_|mailVerdict_|vault_)$/.test(k)) continue;
    assert.ok(en[k], `missing message ${k}`);
  }
  for (const c of ['malware', 'phishing', 'c2', 'suspicious', 'trackers', 'ads']) assert.ok(en[`cat_${c}`] && en[`cat_${c}_help`]);
  const lists = json('chrome/lists.json');
  assert.ok(lists.domains.length > 5 && lists.brands.length > 10);
  assert.ok(!lists.domains.some((d) => d.category === 'trackers'), 'trackers live in rulesets');
});
