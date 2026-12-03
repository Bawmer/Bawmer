// End-to-end: the built extension in Chromium against a local web server
// (all test domains map to 127.0.0.1). First without the SecureShield app
// (bundled lists), then with ssd + ss-webhost (native messaging).
//
//   npm run e2e
//
// SS_BIN_DIR: directory with ssd, ssctl and ss-webhost (default: cargo build).

import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import http from 'node:http';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { after, before, test } from 'node:test';
import { fileURLToPath } from 'node:url';

const { chromium } = createRequire(import.meta.url)('playwright');
const root = fileURLToPath(new URL('../../..', import.meta.url));
const extDir = fileURLToPath(new URL('../../dist/chrome', import.meta.url));
const EXT_ID = 'ninmakhkmlbhlfjkknemgebialkhmibm';
const work = mkdtempSync(join(tmpdir(), 'ss-ext-e2e-'));

const hits = [];
let port;
const server = http.createServer((req, res) => {
  hits.push(`${req.headers.host?.split(':')[0]}${req.url}`);
  const html = (body) => {
    res.writeHead(200, { 'content-type': 'text/html' });
    res.end(`<!doctype html><title>t</title>${body}`);
  };
  if (req.url === '/tracked') {
    html(`<h1 id="ok">shop</h1><script src="http://trackers.secureshield.test:${port}/t.js"></script>`);
  } else if (req.url === '/t.js') {
    res.writeHead(200, { 'content-type': 'text/javascript' });
    res.end('window.trackerLoaded = true;');
  } else if (req.url.endsWith('.exe')) {
    res.writeHead(200, { 'content-type': 'application/octet-stream', 'content-disposition': 'attachment; filename="x.exe"' });
    res.end('MZ not really');
  } else if (req.url === '/login') {
    html('<form><input id="u" name="email" type="email"><input id="p" name="password" type="password"><button>go</button></form>');
  } else if (req.url === '/download') {
    html(`<a id="dl" href="http://malware.secureshield.test:${port}/payload.exe" download>get</a>`);
  } else {
    html(`<h1 id="ok">${req.headers.host}</h1>`);
  }
});

const bins = {};
before(async () => {
  await new Promise((r) => server.listen(0, '127.0.0.1', r));
  port = server.address().port;
  let dir = process.env.SS_BIN_DIR;
  if (!dir) {
    execFileSync('cargo', ['build', '-q', '--bin', 'ssd', '--bin', 'ssctl', '--bin', 'ss-webhost'], { cwd: root, stdio: 'inherit' });
    dir = join(root, 'target', 'debug');
  }
  for (const b of ['ssd', 'ssctl', 'ss-webhost']) bins[b] = join(dir, process.platform === 'win32' ? `${b}.exe` : b);
});

after(() => {
  server.close();
  rmSync(work, { recursive: true, force: true });
});

const url = (host, path = '/') => `http://${host}:${port}${path}`;

async function launch(profile, env = {}) {
  const ctx = await chromium.launchPersistentContext(profile, {
    channel: 'chromium',
    headless: true,
    acceptDownloads: true,
    env: { ...process.env, ...env },
    args: [
      `--disable-extensions-except=${extDir}`,
      `--load-extension=${extDir}`,
      '--host-resolver-rules=MAP *.secureshield.test 127.0.0.1, MAP *.example.test 127.0.0.1, MAP paypa1.com 127.0.0.1',
    ],
  });
  try {
    const ours = (w) => w.url().startsWith(`chrome-extension://${EXT_ID}/`);
    let sw = ctx.serviceWorkers().find(ours);
    sw ??= await ctx.waitForEvent('serviceworker', { predicate: ours, timeout: 15000 });
    // Wait until start-up finished (rules installed).
    for (let i = 0; i < 50; i++) {
      const n = await sw.evaluate(async () => (await chrome.declarativeNetRequest?.getDynamicRules())?.length ?? 0);
      if (n > 0) break;
      await new Promise((r) => setTimeout(r, 100));
    }
    return { ctx, sw };
  } catch (e) {
    await ctx.close(); // never leave a browser behind (it keeps node alive)
    throw e;
  }
}

/** Navigate; redirects and the HTTPS fallback may abort the first load. */
async function open(page, target) {
  await page.goto(target).catch(() => {});
  await page.waitForLoadState('load').catch(() => {});
}

async function waitUrl(page, pred, ms = 10000) {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    if (pred(page.url())) return page.url();
    await new Promise((r) => setTimeout(r, 100));
  }
  assert.fail(`unexpected url ${page.url()}`);
}

const warningFor = (host) => (u) =>
  u.startsWith(`chrome-extension://${EXT_ID}/warning.html`) && decodeURIComponent(u).includes(`//${host}`);
const text = (page, sel) =>
  page.waitForFunction((s) => document.querySelector(s)?.textContent, sel).then((h) => h.jsonValue());

test('offline: lists, heuristics, trackers, HTTPS fallback, downloads, anti-fingerprinting', async () => {
  const { ctx, sw } = await launch(join(work, 'profile-offline'));
  try {
    const page = await ctx.newPage();

    // Listed phishing page -> warning, no proceed button without confirmation.
    await open(page, url('phishing.secureshield.test'));
    await waitUrl(page, warningFor('phishing.secureshield.test'));
    assert.equal(await text(page, '#badge'), 'Phishing');
    assert.equal(await page.isVisible('#proceed-warn'), false);
    assert.ok(!hits.includes('phishing.secureshield.test/'), 'the page itself was never fetched');

    // Forged warning pages (any site can open the web-accessible page):
    // the fragment's verdict and text are ignored, a clean address just loads,
    // and the page does nothing inside a frame. Audit B-01.
    const forged = (u, extra) => `chrome-extension://${EXT_ID}/warning.html#c=malware&a=warn&r=${encodeURIComponent('Call +1 555 0100 now')}${extra}&u=${encodeURIComponent(u)}`;
    await open(page, forged(url('phishing.secureshield.test', '/x'), ''));
    await waitUrl(page, warningFor('phishing.secureshield.test'));
    assert.equal(await text(page, '#badge'), 'Phishing');
    assert.doesNotMatch(await text(page, '#reason'), /555/);
    assert.equal(await page.isVisible('#proceed-warn'), false, 'block verdict, not the forged "warn"');
    const blocked = await page.evaluate(() => chrome.runtime.sendMessage({ type: 'proceed', url: location.hash.split('&u=')[1] && decodeURIComponent(location.hash.split('&u=')[1]) }));
    assert.equal(blocked.ok, false, 'blocked site needs the confirmation');
    await open(page, forged(url('clean.example.test', '/'), ''));
    await waitUrl(page, (u) => u.startsWith(url('clean.example.test')));
    await page.waitForSelector('#ok');
    await page.setContent(`<iframe id="f" src="${forged(url('suspicious.secureshield.test', '/'), '')}"></iframe>`);
    const frame = await (await page.waitForSelector('#f')).contentFrame();
    await frame.waitForLoadState('load');
    await new Promise((r) => setTimeout(r, 500));
    assert.equal(await frame.evaluate(() => document.body.textContent.trim()), '', 'framed warning page stays empty');

    // Look-alike domain caught by the heuristics.
    await open(page, url('paypa1.com', '/signin'));
    await waitUrl(page, warningFor('paypa1.com'));
    assert.match(await text(page, '#reason'), /look-alike of "paypal"/);

    // Suspicious -> warning with "continue anyway", which works once.
    await open(page, url('suspicious.secureshield.test', '/page'));
    await waitUrl(page, warningFor('suspicious.secureshield.test'));
    await page.click('#proceed-warn');
    await waitUrl(page, (u) => u.startsWith(url('suspicious.secureshield.test')));
    await page.waitForSelector('#ok');

    // Clean site: HTTPS upgrade fails (plain http server) -> falls back;
    // the third-party tracker script is blocked.
    await open(page, url('shop.example.test', '/tracked'));
    await waitUrl(page, (u) => u.startsWith(url('shop.example.test')));
    await page.waitForSelector('#ok');
    assert.equal(await page.evaluate(() => window.trackerLoaded ?? false), false);
    assert.ok(!hits.some((h) => h.startsWith('trackers.secureshield.test')), 'tracker never requested');
    const exceptions = await sw.evaluate(async () => (await chrome.storage.local.get('httpsExceptions')).httpsExceptions);
    assert.ok(exceptions.includes('shop.example.test'), JSON.stringify(exceptions));

    // Anti-fingerprinting in the page world.
    assert.equal(await page.evaluate(() => navigator.hardwareConcurrency), 4);
    const differs = await page.evaluate(() => {
      const c = document.createElement('canvas');
      c.width = 64;
      c.height = 64;
      const x = c.getContext('2d');
      x.fillStyle = '#808080';
      x.fillRect(0, 0, 64, 64);
      return x.getImageData(0, 0, 64, 64).data.some((v, i) => i % 4 === 0 && v !== 128);
    });
    assert.ok(differs, 'canvas readout carries noise');

    // Download from a malware address is cancelled.
    await open(page, url('files.example.test', '/download'));
    await page.click('#dl');
    await new Promise((r) => setTimeout(r, 1500));
    const downloads = await sw.evaluate(() => chrome.downloads.search({}));
    assert.ok(!downloads.some((d) => d.state === 'complete' && d.url.includes('malware')), JSON.stringify(downloads));

    // Popup reports basic (offline) mode.
    const popup = await ctx.newPage();
    await popup.goto(`chrome-extension://${EXT_ID}/popup.html`);
    await popup.waitForSelector('#mode:not(:empty)');
    assert.equal(await popup.textContent('#mode'), 'Basic');
  } finally {
    await ctx.close();
  }
});

test('with the SecureShield app: service verdicts, user block list, reports', async () => {
  const data = join(work, 'data');
  const ssctl = (...a) => execFileSync(bins.ssctl, ['--data-dir', data, ...a], { encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'] });
  ssctl('sigdb', 'keygen', '--out', join(work, 'keys'));
  ssctl('sigdb', 'trust', join(work, 'keys', 'signing.pub'));
  ssctl('sigdb', 'build', '--rules', join(root, 'signatures/baseline.yar'), '--hashes', join(root, 'signatures/hashes.json'),
    '--web', join(root, 'signatures/web.json'), '--breaches', join(root, 'signatures/breaches.json'), '--version', '1', '--key', join(work, 'keys', 'signing.key'), '--out', join(work, 'b.ssdb'));
  ssctl('sigdb', 'install', join(work, 'b.ssdb'));
  ssctl('web', 'block', 'blocked-by-user.example.test');
  // Password vault: trial licence, a vault with one login, the agent unlocked.
  ssctl('license', 'set', 'trial');
  const vaultEnv = { ...process.env, SS_VAULT: join(work, 'vault.ssv'), SS_VAULT_AGENT: process.platform === 'win32'
    ? `\\\\.\\pipe\\SecureShield.VaultE2E.${process.pid}` : join(work, 'vault.sock') };
  const MASTER = 'correct horse battery staple 42\n';
  const vctl = (input, ...a) => execFileSync(bins.ssctl, ['--data-dir', data, 'vault', '--password-stdin', ...a], { encoding: 'utf8', input, env: vaultEnv });
  vctl(MASTER, 'init');
  vctl(`${MASTER}hunter2-e2e-Secret\n`, 'add', '--title', 'Login test', '--user', 'alice@example.test', '--url', 'http://login.example.test', '--password');
  // (--password reads the entry password as the next stdin line after the master)
  const agentProc = spawn(bins.ssctl, ['--data-dir', data, 'vault', 'serve'], { stdio: 'ignore', env: vaultEnv });
  const ssd = spawn(bins.ssd, ['run', '--data-dir', data, '--dns-listen', '127.0.0.1:0'], { stdio: 'ignore' });
  const profile = join(work, 'profile-app');
  mkdirSync(join(profile, 'NativeMessagingHosts'), { recursive: true });
  writeFileSync(join(profile, 'NativeMessagingHosts', 'com.secureshield.webhost.json'), JSON.stringify({
    name: 'com.secureshield.webhost',
    description: 'SecureShield',
    path: bins['ss-webhost'],
    type: 'stdio',
    allowed_origins: [`chrome-extension://${EXT_ID}/`],
  }));
  try {
    for (let i = 0; i < 50; i++) {
      try {
        if (ssctl('web', 'status').includes('web shield  on')) break;
      } catch { /* not up yet */ }
      await new Promise((r) => setTimeout(r, 200));
    }
    for (let i = 0; i < 50; i++) {
      try {
        vctl(MASTER, 'unlock');
        break;
      } catch { await new Promise((r) => setTimeout(r, 200)); }
    }
    const { ctx, sw } = await launch(profile, { SS_DATA_DIR: data, SS_VAULT_AGENT: vaultEnv.SS_VAULT_AGENT });
    try {
      for (let i = 0; i < 50 && !(await sw.evaluate(() => globalThis.__ssOnline?.() ?? false)); i++) {
        await new Promise((r) => setTimeout(r, 100));
      }
      const page = await ctx.newPage();
      await open(page, url('c2.secureshield.test'));
      await waitUrl(page, warningFor('c2.secureshield.test'));
      assert.equal(await text(page, '#via'), 'Checked by the SecureShield app.');

      // Only the app knows the user's block list.
      await open(page, url('blocked-by-user.example.test'));
      await waitUrl(page, warningFor('blocked-by-user.example.test'));
      assert.match(await text(page, '#reason'), /block list/);

      const popup = await ctx.newPage();
      await popup.goto(`chrome-extension://${EXT_ID}/popup.html`);
      await popup.waitForSelector('#mode:not(:empty)');
      assert.equal(await popup.textContent('#mode'), 'App');

      // The extension's reports reach the service's event log.
      let events = '';
      for (let i = 0; i < 30 && !events.includes('browser'); i++) {
        await new Promise((r) => setTimeout(r, 200));
        events = ssctl('web', 'events');
      }
      assert.match(events, /browser\s+block\s+c2/);

      // Tracker report: blocked tracker requests are counted per network and
      // reach the service's daily table.
      const tracked = await ctx.newPage();
      await open(tracked, url('shop.example.test', '/tracked'));
      await waitUrl(tracked, (u) => u.startsWith(url('shop.example.test')));
      await tracked.waitForSelector('#ok');
      let report = '';
      for (let i = 0; i < 30 && !report.includes('SecureShield test'); i++) {
        await sw.evaluate(() => globalThis.__ssCollectTrackers());
        report = ssctl('privacy', 'trackers', '--days', '2');
        if (!report.includes('SecureShield test')) await new Promise((r) => setTimeout(r, 200));
      }
      assert.match(report, /SecureShield test\s+[1-9]/);
      const summary = await popup.evaluate(() => chrome.runtime.sendMessage({ type: 'trackers' }));
      assert.ok(summary.today >= 1 && summary.top.some(([o]) => o === 'SecureShield test'), JSON.stringify(summary));
      await tracked.close();

      // Autofill: the popup lists the login for this site and fills it on click.
      const login = await ctx.newPage();
      await open(login, url('login.example.test', '/login'));
      await waitUrl(login, (u) => u === url('login.example.test', '/login'));
      await login.waitForSelector('#p');
      const tabId = await sw.evaluate(async (u) => (await chrome.tabs.query({})).find((x) => x.url === u)?.id, `${url('login.example.test', '/login')}`);
      const found = await popup.evaluate((id) => chrome.runtime.sendMessage({ type: 'vaultFind', tabId: id }), tabId);
      assert.equal(found.state, 'unlocked');
      assert.deepEqual(found.items.map((i) => [i.title, i.username]), [['Login test', 'alice@example.test']]);
      assert.ok(!JSON.stringify(found).includes('hunter2-e2e'), 'no secrets in the list');
      const filled = await popup.evaluate(([id, entry]) => chrome.runtime.sendMessage({ type: 'vaultFill', tabId: id, entry }), [tabId, found.items[0].id]);
      assert.deepEqual(filled, { ok: true, filled: ['username', 'password'] });
      assert.equal(await login.inputValue('#u'), 'alice@example.test');
      assert.equal(await login.inputValue('#p'), 'hunter2-e2e-Secret');
      // Another site gets nothing, even with the entry id.
      const other = await ctx.newPage();
      await open(other, url('other.example.test', '/login'));
      await waitUrl(other, (u) => u === url('other.example.test', '/login'));
      await other.waitForSelector('#p');
      const otherId = await sw.evaluate(async (u) => (await chrome.tabs.query({})).find((x) => x.url === u)?.id, `${url('other.example.test', '/login')}`);
      const none = await popup.evaluate((id) => chrome.runtime.sendMessage({ type: 'vaultFind', tabId: id }), otherId);
      assert.deepEqual(none.items, []);
      const refused = await popup.evaluate(([id, entry]) => chrome.runtime.sendMessage({ type: 'vaultFill', tabId: id, entry }), [otherId, found.items[0].id]);
      assert.deepEqual(refused, { ok: false, error: 'mismatch' });
      assert.equal(await other.inputValue('#p'), '');
      vctl('', 'lock');
      const locked = await popup.evaluate((id) => chrome.runtime.sendMessage({ type: 'vaultFind', tabId: id }), tabId);
      assert.equal(locked.state, 'locked');
    } finally {
      await ctx.close();
    }
  } finally {
    ssd.kill();
    agentProc.kill();
  }
});
