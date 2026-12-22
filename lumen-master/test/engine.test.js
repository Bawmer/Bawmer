import test, { after } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import http from 'node:http';
import crypto from 'node:crypto';
import { fork } from 'node:child_process';
import { decodeTo, readWav, writeWav, writeAudio, ffmpeg, FORMATS } from '../engine/audio.js';
import { separate, SEGMENT, mismatch } from '../engine/separate.js';
import { ensureModel, MODELS } from '../engine/models.js';
import { measure } from '../dsp/loudness.js';
import { versionSettings } from '../dsp/master.js';
import { song } from './material.js';

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'lumen-')); after(() => fs.rmSync(tmp, { recursive: true, force: true }));
const rms = (a, b) => { let e = 0; for (let i = 0; i < a.length; i++) e += (a[i] - (b ? b[i] : 0)) ** 2; return Math.sqrt(e / a.length); };

test('every export format round-trips', async () => {
  const [L, R] = song(3, 48000);
  for (const [id, f] of Object.entries(FORMATS)) {
    const out = await writeAudio(tmp, 'rt "' + id + '" ä', L, R, 48000, id); assert.ok(out.endsWith(f.ext));
    await decodeTo(out, path.join(tmp, 'x.wav')); const b = readWav(path.join(tmp, 'x.wav')); assert.equal(b.fs, 48000);
    if (id !== 'mp3') { assert.equal(b.L.length, L.length, id); assert.ok(rms(L, b.L) < { 16: 5e-5, 24: 3e-7, 32: 1e-9 }[f.bits], id + ' ' + rms(L, b.L)); } else assert.ok(Math.abs(measure(b.L, b.R, 48000).lufs - measure(L, R, 48000).lufs) < 0.3);
  }
  const again = await writeAudio(tmp, 'rt "wav16" ä', L, R, 48000, 'wav16'); assert.match(again, /\(2\)\.wav$/); assert.deepEqual(fs.readdirSync(tmp).filter((f) => f.includes('.part')), []);
});
test('mono keeps its level, low rates are converted, junk is refused', async () => {
  const f = path.join(tmp, 'm.wav'), o = path.join(tmp, 'mo.wav'); await ffmpeg(['-y', '-f', 'lavfi', '-i', 'sine=440:r=22050:d=1', '-af', 'volume=8', '-ac', '1', f]);
  await decodeTo(f, o); const a = readWav(o); assert.equal(a.fs, 44100); assert.ok(Math.abs(rms(a.L) - Math.SQRT1_2) < 0.02, String(rms(a.L))); assert.ok(rms(a.L, a.R) < 1e-6);
  const bad = path.join(tmp, 'bad.wav'); fs.writeFileSync(bad, 'nope'); await assert.rejects(decodeTo(bad, o), /no audio/); await assert.rejects(decodeTo(path.join(tmp, 'gone.wav'), o), /no longer/);
});

// A fake network that splits by fixed proportions: checks the chunking maths without a 160 MB model.
const fake = (sources, bad = false) => async (file, gpu) => ({ inputNames: ['mix'], outputNames: ['stems'], release() {}, run: async ({ mix }, { stems }) => {
  const d = stems.data; sources.forEach((_, s) => { for (let i = 0; i < 2 * SEGMENT; i++) d[s * 2 * SEGMENT + i] = mix.data[i] * (gpu && bad ? 0.5 : 0.1 * (s + 1)); });
} });
const four = MODELS.fast.sources, model = { sources: four, parts: [{ file: 'x', take: four }] };
test('overlap-add is seamless and all stems sum to the original', async () => {
  const [L, R] = song(20, 44100);
  for (const shifts of [1, 2]) {
    const { stems } = await separate(L, R, model, { shifts, open: fake(four) }), m = L.reduce((a, v, i) => a + (v + R[i]) / 2, 0) / L.length, k = L.map((v) => (v - m) * 0.1); // DC belongs to "other"
    assert.ok(rms(stems[0][0], k) < 1e-6, 'gain is constant across chunk borders: ' + rms(stems[0][0], k));
    assert.ok(rms(L.map((_, i) => stems.reduce((a, s) => a + s[0][i], 0)), L) < 1e-6);
  }
});
test('a GPU that computes wrong stems is rejected', async () => {
  const [L, R] = song(5, 44100), a = await separate(L, R, model, { gpu: true, open: fake(four, true) }), b = await separate(L, R, model, { gpu: true, open: fake(four) });
  assert.equal(a.device, 'cpu'); assert.equal(b.device, 'gpu'); assert.ok(rms(a.stems[0][0], b.stems[0][0]) < 1e-7); assert.equal(mismatch([NaN], [1]), Infinity);
});
test('splitting can be cancelled', async () => {
  const [L, R] = song(20, 44100), c = new AbortController(); await assert.rejects(separate(L, R, model, { signal: c.signal, open: fake(four), onProgress: () => c.abort() }), { name: 'Cancelled' });
});
test('model download resumes, verifies and refuses damaged files', async () => {
  const body = crypto.randomBytes(300000), ranges = []; let damaged = false;
  const srv = http.createServer((q, s) => { const m = /bytes=(\d+)-/.exec(q.headers.range || ''); ranges.push(m?.[1]); const b = damaged ? Buffer.alloc(300000) : body; if (m) { s.writeHead(206); s.end(b.subarray(+m[1])); } else s.end(b); });
  await new Promise((r) => srv.listen(0, '127.0.0.1', r)); const dir = path.join(tmp, 'models');
  MODELS.test = { sources: four, parts: [{ file: 't.onnx', url: `http://127.0.0.1:${srv.address().port}/`, size: body.length, sha256: crypto.createHash('sha256').update(body).digest('hex'), take: four }] };
  try {
    fs.mkdirSync(dir); fs.writeFileSync(path.join(dir, 't.onnx.part'), body.subarray(0, 100000)); let p = 0; await ensureModel(dir, 'test', { onProgress: (v) => { p = v; } });
    assert.equal(ranges[0], '100000'); assert.equal(p, 1); assert.ok(fs.readFileSync(path.join(dir, 't.onnx')).equals(body));
    fs.rmSync(path.join(dir, 't.onnx')); damaged = true; await assert.rejects(ensureModel(dir, 'test'), /damaged/); assert.deepEqual(fs.readdirSync(dir), []);
  } finally { delete MODELS.test; srv.close(); }
});
test('worker: import → solve → export at another rate → stem bounce', async () => {
  const src = path.join(tmp, 'Song.wav'), [L, R] = song(12, 44100); writeWav(src, L, R, 44100, 24);
  const w = fork(new URL('../engine/worker.js', import.meta.url).pathname, [path.join(tmp, 'cache'), path.join(tmp, 'm2')], { silent: true }); let n = 0; const wait = new Map(), prog = [];
  w.on('message', (m) => { if (m.progress) prog.push(m.progress.value); else if (m.id) { const p = wait.get(m.id); m.error ? p[1](new Error(m.error)) : p[0](m.result); } });
  const call = (method, args) => new Promise((a, b) => { wait.set(++n, [a, b]); w.send({ id: n, method, args }); });
  try {
    const t = await call('import', { file: src }); assert.equal(t.name, 'Song'); assert.equal(t.peaks.length, 3200);
    const settings = versionSettings('modern'), s = await call('solve', { wav: t.wav, analysis: t.analysis, settings }); assert.ok(Math.abs(s.lufs + 10) < 0.2);
    const e = await call('exportMaster', { track: t, settings, dir: tmp, format: 'wav24', rate: 48000, name: 'Song (Modern)' });
    await decodeTo(e.file, path.join(tmp, 'y.wav')); const b = readWav(path.join(tmp, 'y.wav')), m = measure(b.L, b.R, b.fs);
    assert.equal(b.fs, 48000); assert.ok(Math.abs(m.lufs + 10) < 0.25, String(m.lufs)); assert.ok(m.truePeak <= -0.98, String(m.truePeak)); assert.ok(prog.length > 0);
    const parts = [{ wav: t.wav, gain: 0.5, pan: 0 }, { wav: t.wav, gain: 0.5, pan: -1 }], k = readWav((await call('bounce', { parts, name: 'Mix' })).file);
    assert.ok(rms(k.L, L) < 1e-6); assert.ok(Math.abs(rms(k.R) - rms(R) / 2) < 1e-4);
    const x = await call('exportMix', { items: [{ name: 'Hot', parts: [{ wav: t.wav, gain: 9, pan: 0 }] }], dir: tmp, format: 'wav24' }); assert.ok(x.trimDb < -1);
    await assert.rejects(call('nope', {}), /Unknown job/); await assert.rejects(call('toString', {}), /Unknown job/);
  } finally { w.kill(); }
});
