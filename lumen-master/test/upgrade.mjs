// The app was renamed after 1.1.3: installing over the old version must replace it and keep everything.
//   Windows:  node test/upgrade.mjs <folder with the old setup> <folder with the new setup>
//   Linux:    node test/upgrade.mjs <old source folder> <new source folder>   (moves the profile, no installer)
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { createRequire } from 'node:module';
import { execFileSync } from 'node:child_process';
import { writeWav } from '../engine/audio.js';
import { song } from './material.js';

const load = (m) => { for (const base of [import.meta.url, '/']) try { return createRequire(base)(m); } catch { /* next */ } throw new Error(m + ' is missing'); };
const { _electron } = load('playwright'), win = process.platform === 'win32', [oldDir, newDir] = process.argv.slice(2).map((p) => path.resolve(p));
const OLD = 'Lumen Master', NEW = 'Bub Leon Mastering', tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'upgrade-')), config = win ? process.env.APPDATA : path.join(tmp, 'config'), step = (s) => console.log('ok -', s);
const env = { ...process.env, ...(win ? {} : { XDG_CONFIG_HOME: config }) }; delete env.LUMEN_DATA; fs.mkdirSync(config, { recursive: true });
const setup = (dir) => { const f = fs.readdirSync(dir).find((x) => /Setup.*\.exe$/.test(x)); execFileSync(path.join(dir, f), ['/S'], { stdio: 'inherit', timeout: 300000 }); };
const reg = () => execFileSync('reg', ['query', 'HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall', '/s', '/v', 'DisplayName'], { encoding: 'utf8' }).split('\n').filter((l) => /Lumen|Bub Leon/.test(l)).map((l) => l.trim());
const icon = () => execFileSync('reg', ['query', 'HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall', '/s', '/f', 'Bub Leon', '/d'], { encoding: 'utf8' });
const find = (name) => { const base = path.join(process.env.LOCALAPPDATA, 'Programs'); return fs.readdirSync(base, { recursive: true }).filter((f) => path.basename(f) === name + '.exe').map((f) => path.join(base, f)); };
async function start(dir, name) {
  const app = await _electron.launch(win ? { executablePath: find(name)[0], env } : { executablePath: load('electron'), args: [dir, '--no-sandbox'], env }), p = await app.firstWindow();
  await p.waitForFunction(() => window.__lumen); return { app, p };
}
const f = path.join(tmp, 'Night Drive.wav'), [L, R] = song(4, 44100); writeWav(f, L, R, 44100, 24);

if (win) { setup(oldDir); assert.equal(find(OLD).length, 1); step('old version installed'); }
let { app, p } = await start(oldDir, OLD);
await p.evaluate(async (x) => { await __lumen.addFiles([x]); localStorage.gpu = 'off'; }, f); const key = await p.evaluate(() => __lumen.state.tracks[0].key); await p.waitForTimeout(1500); await app.close();
const marker = path.join('models', 'nvidia', 'cuda13-ort1.31.1', 'marker.dll'); fs.mkdirSync(path.dirname(path.join(config, OLD, marker)), { recursive: true }); fs.writeFileSync(path.join(config, OLD, marker), 'x'); step('old version used');

if (win) {
  setup(newDir); assert.deepEqual(find(OLD), [], 'old program removed'); assert.equal(find(NEW).length, 1); const entries = reg(); assert.equal(entries.length, 1, entries.join(' / ')); assert.match(entries[0], /Bub Leon Mastering/); icon();
  const links = [path.join(process.env.APPDATA, 'Microsoft', 'Windows', 'Start Menu', 'Programs'), path.join(process.env.USERPROFILE, 'Desktop')].flatMap((d) => fs.readdirSync(d, { recursive: true })).filter((x) => /(Lumen Master|Bub Leon Mastering)\.lnk$/.test(x)); console.log('shortcuts:', links); assert.ok(links.length > 0 && links.every((x) => x.includes(NEW)), 'shortcuts carry the new name'); step('installed over it: one program, new name'); console.log('folder:', path.dirname(find(NEW)[0]));
}
({ app, p } = await start(newDir, NEW));
await p.waitForFunction(() => __lumen.state.tracks.length === 1 && !__lumen.state.tracks[0].loading, null, { timeout: 30000 });
const t = await p.evaluate(() => ({ key: __lumen.state.tracks[0].key, wav: __lumen.state.tracks[0].wav, gpu: localStorage.gpu })); assert.equal(t.key, key); assert.equal(t.gpu, 'off'); assert.ok(t.wav.includes(NEW) && fs.existsSync(t.wav), t.wav);
assert.ok(fs.existsSync(path.join(config, NEW, marker))); assert.ok(!fs.existsSync(path.join(config, OLD))); await p.click('#play'); await p.waitForTimeout(1500); assert.ok(await p.evaluate(() => /0:0[1-9]/.test(document.body.textContent)), 'plays'); assert.match(await p.title(), /Bub Leon Mastering/); await app.close(); step('session, settings, models and NVIDIA pack moved');
fs.rmSync(tmp, { recursive: true, force: true }); console.log('UPGRADE PASSED');
