// Drives the real app. Needs Playwright (npm i --no-save playwright) and, on Linux, a display (xvfb-run).
// LUMEN_MODELS=<folder with downloaded .onnx files> also runs a real AI split. LUMEN_EXE tests a packaged build.
// LUMEN_SMI='<name>, <driver>, <MiB>, <compute>' with LUMEN_PACK and LUMEN_GPU_MODE=cpu runs the GPU helper without a card.
import { createRequire } from 'node:module';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { writeWav, decodeTo, readWav } from '../engine/audio.js';
import { measure } from '../dsp/loudness.js';
import { song } from './material.js';

const require = createRequire(import.meta.url); let pw; try { pw = require('playwright'); } catch { pw = createRequire('/')('playwright'); }
const root = path.join(import.meta.dirname, '..'), tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'lumen-ui-')), out = path.join(tmp, 'out'), shots = process.env.LUMEN_SHOTS;
const wav = (name, sec, rate, parts) => { const f = path.join(tmp, name + '.wav'), [L, R] = song(sec, rate, parts); writeWav(f, L, R, rate, 24); return f; };
const a = wav('Night Drive', 20, 44100), b = wav('Loop 124', 7.741935, 48000), ref = wav('Reference', 10, 44100, ['drums', 'bass']);
const c = wav('Again', 4, 44100), silent = path.join(tmp, 'Silent.wav'); writeWav(silent, new Float32Array(44100), new Float32Array(44100), 44100, 24);
const data = path.join(tmp, 'data'); fs.mkdirSync(path.join(data, 'models'), { recursive: true });
if (process.env.LUMEN_MODELS) for (const f of fs.readdirSync(process.env.LUMEN_MODELS)) if (f.endsWith('.onnx')) fs.copyFileSync(path.join(process.env.LUMEN_MODELS, f), path.join(data, 'models', f));

const errors = [], launch = async () => {
  const app = await pw._electron.launch({ ...(process.env.LUMEN_EXE ? { executablePath: process.env.LUMEN_EXE, args: [] } : { executablePath: require('electron'), args: [root, ...(process.platform === 'linux' ? ['--no-sandbox'] : [])] }), env: { ...process.env, LUMEN_DATA: data, NODE_OPTIONS: '' } });
  const p = await app.firstWindow(); p.on('pageerror', (e) => errors.push(String(e))); p.on('console', (m) => { if (m.type() === 'error') errors.push(m.text()); });
  await p.waitForFunction(() => window.__lumen); return [app, p];
};
let [app, p] = await launch(); const step = (s) => console.log('ok -', s), shot = async (n) => { if (shots) await p.screenshot({ path: path.join(shots, n + '.png') }); };
const solved = () => p.waitForFunction(() => { const t = __lumen.state.current; return t && Object.keys(t.solved).length === 3 && [...document.querySelectorAll('#versions output')].every((o) => !o.textContent.includes('…')); }, null, { timeout: 60000 });
const st = () => p.evaluate(() => ({ ...__lumen.player.state }));
try {
  await shot('0-empty');
  // The system dialog is replaced; everything after the choice is real.
  const pick = (dir) => app.evaluate(({ dialog }, d) => { dialog.showOpenDialog = async () => ({ canceled: !d, filePaths: d ? [d] : [] }); }, dir), folderText = () => p.textContent('#render-open');
  const standard = await folderText(); assert.match(standard, /Bub Leon Mastering$/); await pick(null); await p.click('#render-change'); assert.equal(await folderText(), standard); await pick(out); await p.click('#render-change'); await p.waitForFunction((o) => document.querySelector('#render-open').textContent === o, out);
  await p.click('#render-default'); assert.equal(await folderText(), standard); await p.click('#render-change'); await p.waitForFunction((o) => document.querySelector('#render-open').textContent === o, out); step('render folder can be changed and reset');
  await p.evaluate((f) => __lumen.addFiles(f), [a, b]); await solved();
  assert.deepEqual(await p.$$eval('#tracks strong', (e) => e.map((x) => x.textContent)), ['Night Drive', 'Loop 124']); step('import and three masters');
  assert.deepEqual((await p.$$eval('#versions output', (e) => e.map((x) => parseFloat(x.textContent.replace('−', '-'))))).map(Math.round), [-13, -10, -7]);

  await p.keyboard.press('Space'); await p.waitForTimeout(3500); const s1 = await st(); assert.ok(s1.playing && s1.pos > 44100, JSON.stringify(s1)); assert.ok(s1.short > -30 && s1.peak < 1, JSON.stringify(s1)); step('live preview plays through the chain'); await shot('1-master');
  await p.click('[data-ab="0"]'); await p.waitForTimeout(3300); const o = await st(); await p.click('[data-ab="1"]'); await p.waitForTimeout(3300); const m = await st();
  assert.ok(Math.abs(o.short - m.short) < 1.5, `level-matched A/B ${o.short} vs ${m.short}`); step('A/B is level matched');
  await p.click('#match'); await p.waitForTimeout(3300); const loud = await st(); assert.ok(Math.abs(loud.short + 10) < 1.5, 'unmatched preview loudness ' + loud.short); step('preview loudness equals the target');
  const box = await p.locator('#wave').boundingBox(); await p.mouse.move(box.x + box.width * 0.5, box.y + 20); await p.mouse.down(); await p.mouse.move(box.x + box.width * 0.6, box.y + 20, { steps: 4 }); await p.mouse.up(); await p.waitForTimeout(3000);
  const l = await st(); assert.ok(l.pos >= 0.49 * 20 * 44100 && l.pos <= 0.61 * 20 * 44100, 'loop ' + l.pos); await p.click('#unloop'); step('loop region');

  const k = p.locator('.knob', { hasText: 'Loudness' }); await k.focus(); for (let i = 0; i < 4; i++) await p.keyboard.press('ArrowDown'); await p.waitForTimeout(400); await solved();
  assert.equal(await p.evaluate(() => __lumen.state.current.settings.modern.loudness), -12); await p.waitForFunction(() => Math.abs(__lumen.state.current.solved.modern.lufs + 12) < 0.2); step('knob changes are solved again');
  await p.evaluate((f) => __lumen.loadRef(f), ref); await p.waitForFunction(() => document.querySelector('#ref-box em')); step('reference match'); await p.waitForTimeout(800);

  await p.click('#export'); await shot('2-export'); await p.click('.actions .primary'); await p.waitForSelector('.toast .btn', { timeout: 60000 });
  const file = path.join(out, 'Night Drive (Modern master).wav'); await decodeTo(file, path.join(tmp, 'x.wav')); const x = readWav(path.join(tmp, 'x.wav')), q = measure(x.L, x.R, x.fs);
  assert.ok(Math.abs(q.lufs + 12) < 0.3 && q.truePeak <= -0.98, JSON.stringify(q)); assert.equal(x.L.length, 20 * 44100); step(`export measures ${q.lufs.toFixed(2)} LUFS, ${q.truePeak.toFixed(2)} dBTP`);
  await p.click('#tracks li:nth-child(2) button'); await solved(); await p.waitForFunction(() => __lumen.player.rate === 48000); step('switch to a 48 kHz track');

  await p.evaluate((f) => Promise.all([__lumen.addFiles([f]), __lumen.addFiles([f])]), c); await p.waitForFunction(() => __lumen.state.tracks.length === 3 && !__lumen.state.tracks[2].loading); step('the same file twice is one track');
  { const [L, R] = song(4, 44100); writeWav(c, L.map((v) => v / 2), R.map((v) => v / 2), 44100, 24); } const was = await p.evaluate(() => __lumen.state.tracks[2].analysis.lufs); await p.evaluate((f) => __lumen.addFiles([f]), c);
  assert.ok(Math.abs(was - 6.02 - await p.evaluate(() => __lumen.state.tracks[2].analysis.lufs)) < 0.1); step('a mix exported again is reloaded');
  await p.evaluate((f) => __lumen.loadRef(f), silent); assert.equal(await p.evaluate(() => __lumen.state.current.ref), null); step('a silent reference is refused'); errors.length = 0;

  await p.click('#tracks li:nth-child(1) button'); await p.click('[data-tab=stems]'); await p.waitForSelector('#split'); await p.waitForTimeout(300); await shot('3-models');
  if (process.env.LUMEN_MODELS) {
    if (process.env.LUMEN_SMI) { await p.click('#gputest'); await p.waitForSelector('#report', { timeout: 200000 }); const text = await p.textContent('#report'); assert.match(text, /PASSED/); assert.match(text, /RTX 4070/); await shot('3b-card-test'); await p.click('dialog .btn.primary'); step('card test: ' + text.split('\n').slice(-2).join('; ')); }
    await p.click('#split'); await p.waitForTimeout(4000); await shot('4-splitting'); await p.waitForSelector('.stem', { timeout: 240000 }); await p.waitForTimeout(500); assert.equal(await p.locator('.stem').count(), 4); step('AI split'); if (process.env.LUMEN_SMI) { assert.match(await p.textContent('#tab-stems .hint'), /computed on NVIDIA/); step('split ran through the GPU helper'); }
    await p.click('text=Instrumental'); if (!(await st()).playing) await p.click('#play'); await p.waitForTimeout(1500); assert.ok((await st()).playing); await shot('5-stems');
    // The drag itself is a system gesture; what matters is that the DAW gets a file that stays.
    await app.evaluate(({ BrowserWindow }) => { const w = BrowserWindow.getAllWindows()[0].webContents; w.startDrag = (x) => { w.dragged = x.file; }; });
    await p.evaluate(() => lumen.drag(__lumen.state.current.stems.stems[0].wav, __lumen.prefs.dir)); await p.waitForTimeout(700); assert.ok(fs.existsSync(path.join(out, 'Stems', 'Night Drive - Drums.wav'))); assert.match(await app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows()[0].webContents.dragged), /out.Stems.Night Drive - Drums\.wav$/); step('dragged stems go to the render folder');
    { const block = path.join(tmp, 'gone'); fs.writeFileSync(block, ''); await p.evaluate((d) => lumen.drag(__lumen.state.current.stems.stems[0].wav, d), path.join(block, 'x')); await p.waitForSelector('.toast:has-text("cannot be used")'); step('a missing drive gives a clear message'); }
    await p.click('text=All stems'); await p.click('#export'); await p.click('.actions .primary'); await p.waitForFunction(() => [...document.querySelectorAll('.toast')].some((t) => /4 files/.test(t.textContent)), null, { timeout: 60000 });
    let sum = null; for (const n of ['Drums', 'Bass', 'Vocals', 'Other']) { await decodeTo(path.join(out, `Night Drive - ${n}.wav`), path.join(tmp, 'y.wav')); const y = readWav(path.join(tmp, 'y.wav')); sum ? sum.forEach((v, i) => { sum[i] = v + y.L[i]; }) : sum = y.L; }
    await decodeTo(a, path.join(tmp, 'z.wav')); const z = readWav(path.join(tmp, 'z.wav')); let e = 0; for (let i = 0; i < z.L.length; i++) e = Math.max(e, Math.abs(z.L[i] - sum[i])); assert.ok(e < 1e-5, 'null test ' + e); step('exported stems null against the original');
    await p.click('#bounce'); await p.waitForFunction(() => __lumen.state.current.name === 'Night Drive mix'); await solved(); assert.ok(fs.existsSync(path.join(out, 'Mixes', 'Night Drive mix.wav'))); step('stem mix goes to mastering');
  }
  await app.close(); [app, p] = await launch(); await p.waitForFunction(() => __lumen.state.tracks.length >= 2 && __lumen.state.current && !__lumen.state.tracks.some((t) => t.loading)); assert.equal(await p.evaluate(() => __lumen.state.tracks[0].settings.modern.loudness), -12); assert.equal(await p.textContent('#render-open'), out); step('session is restored');
  assert.deepEqual(errors, []); step('no errors in the window'); console.log('ALL PASSED');
} catch (e) { await shot('failure').catch(() => {}); console.error(e, errors); if (fs.existsSync(path.join(data, 'engine.log'))) console.error(fs.readFileSync(path.join(data, 'engine.log'), 'utf8')); process.exitCode = 1; } finally { await app.close().catch(() => {}); fs.rmSync(tmp, { recursive: true, force: true }); }
