// Build the browser extension (Chrome/Edge, Firefox) and the Thunderbird
// add-in into dist/. Lists and request rulesets come from the signed
// signature sources (../signatures/web.json).
//
//   node build.mjs [--out dist] [--web ../signatures/web.json]

import { cpSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { ownedBlockRules } from './src/lib/rules.js';

const here = dirname(fileURLToPath(import.meta.url));
const arg = (name, def) => {
  const i = process.argv.indexOf(name);
  return i > 0 ? process.argv[i + 1] : def;
};
const out = arg('--out', join(here, 'dist'));
const webPath = arg('--web', join(here, '..', 'signatures', 'web.json'));
const version = readFileSync(join(here, '..', 'Cargo.toml'), 'utf8').match(/^version = "([^"]+)"/m)[1];

/** Chrome extension ID key (public key only; fixes the ID to ninmakhkmlbhlfjkknemgebialkhmibm). */
export const CHROME_KEY = 'MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEAsRChJ9V7qB2gEMzcU2X/6r4E88+UDFADD2QybcV2oklxSFqacf3k1TwYZgy3DBd7T5EbIxIBCvYQMS17VDWY/9OL47Pdeoz9hqtCmO/FKRq7Ild1VjrSxVI2vW+5CLh7q5DpfutevZcWSookY8tNZNM4AHld6UDbCxEZzC9LyDisNwFbwLEDUrAXyZt4dUgy4p8pUJZCKNo6QojjGpABd6CEyoVeXer5IZ97jwUJOsQvWadnki1O2USYrHOMg+Lr7Tqs7vI0p3FmlmTiISUecOe1nUym+X4tx0aFU4O1iLqtdH6Y14/nOycfwCBoS4htDIqIFpViayEg564Lnc4IjwIDAQAB';
export const FIREFOX_ID = 'webshield@secureshield.test';
export const THUNDERBIRD_ID = 'mailshield@secureshield.test';

const web = JSON.parse(readFileSync(webPath, 'utf8'));
const byCat = (...cats) => web.domains.filter((d) => cats.includes(d.category));
export const lists = {
  domains: byCat('malware', 'phishing', 'c2', 'suspicious'),
  urls: web.urls,
  brands: web.brands,
};

const base = {
  manifest_version: 3,
  name: '__MSG_extName__',
  description: '__MSG_extDescription__',
  version,
  default_locale: 'en',
  icons: { 16: 'icons/16.png', 32: 'icons/32.png', 48: 'icons/48.png', 128: 'icons/128.png' },
  action: { default_popup: 'popup.html', default_icon: { 16: 'icons/16.png', 32: 'icons/32.png' } },
  permissions: [
    'declarativeNetRequestWithHostAccess', 'webNavigation', 'downloads', 'notifications',
    'storage', 'scripting', 'nativeMessaging', 'alarms', 'declarativeNetRequestFeedback',
  ],
  host_permissions: ['<all_urls>'],
  declarative_net_request: {
    rule_resources: [
      { id: 'trackers', enabled: true, path: 'rules/trackers.json' },
      { id: 'ads', enabled: false, path: 'rules/ads.json' },
    ],
  },
  web_accessible_resources: [{ resources: ['warning.html'], matches: ['<all_urls>'] }],
  content_security_policy: { extension_pages: "script-src 'self'; object-src 'none'" },
};

const manifests = {
  chrome: {
    ...base,
    key: CHROME_KEY,
    minimum_chrome_version: '121',
    background: { service_worker: 'background.js', type: 'module' },
  },
  firefox: {
    ...base,
    background: { scripts: ['background.js'], type: 'module' },
    browser_specific_settings: { gecko: { id: FIREFOX_ID, strict_min_version: '128.0' } },
  },
};

function writeJson(p, v) {
  mkdirSync(dirname(p), { recursive: true });
  writeFileSync(p, `${JSON.stringify(v, null, 1)}\n`);
}

export function build() {
  rmSync(out, { recursive: true, force: true });
  for (const [target, manifest] of Object.entries(manifests)) {
    const dir = join(out, target);
    cpSync(join(here, 'src'), dir, { recursive: true });
    writeJson(join(dir, 'manifest.json'), manifest);
    writeJson(join(dir, 'lists.json'), lists);
    const owners = web.owners ?? [];
    const trackers = ownedBlockRules(byCat('trackers').map((d) => d.domain), owners);
    const ads = ownedBlockRules(byCat('ads').map((d) => d.domain), owners);
    writeJson(join(dir, 'rules', 'trackers.json'), trackers.rules);
    writeJson(join(dir, 'rules', 'ads.json'), ads.rules);
    writeJson(join(dir, 'rules', 'owners.json'), { trackers: trackers.owners, ads: ads.owners });
  }
  const tb = join(out, 'thunderbird');
  cpSync(join(here, 'thunderbird'), tb, { recursive: true });
  for (const p of ['lib/native.js', 'lib/b64.js', 'page.css', 'icons', '_locales']) {
    cpSync(join(here, 'src', p), join(tb, p), { recursive: true });
  }
  writeJson(join(tb, 'manifest.json'), {
    manifest_version: 3,
    name: '__MSG_mailName__',
    description: '__MSG_mailDescription__',
    version,
    default_locale: 'en',
    icons: { 32: 'icons/32.png', 128: 'icons/128.png' },
    background: { scripts: ['background.js'], type: 'module' },
    message_display_action: { default_popup: 'popup.html', default_icon: 'icons/32.png', default_title: '__MSG_mailName__' },
    permissions: ['messagesRead', 'messagesModify', 'messagesModifyPermanent', 'nativeMessaging', 'notifications'],
    browser_specific_settings: { gecko: { id: THUNDERBIRD_ID, strict_min_version: '128.0' } },
  });
  return out;
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  console.log(`built ${build()} (version ${version})`);
}
