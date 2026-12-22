import test, { after } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import http from 'node:http';
import crypto from 'node:crypto';
import { fork } from 'node:child_process';
import { decodeTo, readWav, writeWav, writeAudio, ffmpeg, FORMATS, prepareFolder } from '../engine/audio.js';
import { separate, SEGMENT, mismatch } from '../engine/separate.js';
import { testCard } from '../engine/gputest.js';
import zlib from 'node:zlib';
import { parseSmi, ensurePack, openCuda } from '../engine/nvidia.js';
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
const fake = (sources, bad = false) => async () => ({ inputNames: ['mix'], outputNames: ['stems'], release() {}, run: async ({ mix }, { stems }) => {
  const d = stems.data; sources.forEach((_, s) => { for (let i = 0; i < 2 * SEGMENT; i++) d[s * 2 * SEGMENT + i] = mix.data[i] * (bad ? 0.5 : 0.1 * (s + 1)); });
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
test('GPU: verified once, wrong or failing cards fall back to the processor', async () => {
  const [L, R] = song(12, 44100), open = fake(four), seen = new Set(), trust = { has: (f) => seen.has(f), add: (f) => seen.add(f) }; let cpu = 0; const counted = (...a) => { cpu++; return open(...a); };
  const card = (scale, dieAt = Infinity) => { let n = 0; return { trust, open: async () => ({ async infer(x, y) { if (++n > dieAt) throw new Error('out of memory'); four.forEach((_, s) => { for (let i = 0; i < 2 * SEGMENT; i++) y[s * 2 * SEGMENT + i] = x[i] * scale * (s + 1); }); return y; }, async release() {} }) }; };
  const ref = await separate(L, R, model, { open }), same = (r) => assert.ok(rms(r.stems[0][0], ref.stems[0][0]) < 1e-6);
  const wrong = await separate(L, R, model, { gpu: card(0.3), open }); assert.equal(wrong.device, 'cpu'); assert.match(wrong.reason, /different/); same(wrong); assert.equal(seen.size, 0);
  const good = await separate(L, R, model, { gpu: card(0.1), open: counted }); assert.equal(good.device, 'gpu'); assert.equal(cpu, 1); same(good);
  const again = await separate(L, R, model, { gpu: card(0.1), open: counted }); assert.equal(again.device, 'gpu'); assert.equal(cpu, 1, 'no second check'); same(again);
  const oom = await separate(L, R, model, { gpu: card(0.1, 1), open }); assert.equal(oom.device, 'cpu'); assert.match(oom.reason, /memory/); same(oom);
  assert.equal(mismatch([NaN], [1]), Infinity);
});
test('a silent passage does not disqualify a good card', async () => {
  const n = SEGMENT * 3, L = new Float32Array(n); for (let i = 0; i < n; i++) L[i] = i < SEGMENT * 0.9 || i > SEGMENT * 2.1 ? Math.sin(i * 0.05) * 0.5 : 0;
  const net = async () => ({ async infer(x, y) { for (let i = 0; i < y.length; i++) y[i] = x[i % (2 * SEGMENT)] * 0.25 + (Math.random() - 0.5) * 1e-6; return y; }, async release() {} });
  assert.equal((await separate(L, L, model, { gpu: { open: net, trust: { has: () => false, add() {} } }, open: net })).device, 'gpu');
});
test('files beyond 2 GB can be read', () => {
  const f = path.join(tmp, 'big.wav'), h = Buffer.alloc(44), size = 2.2e9; h.write('RIFF'); h.write('WAVEfmt ', 8); h.writeUInt32LE(16, 16); h.writeUInt16LE(3, 20); h.writeUInt16LE(2, 22); h.writeUInt32LE(44100, 24); h.writeUInt16LE(32, 34); h.write('data', 36); h.writeUInt32LE(size, 40);
  const fd = fs.openSync(f, 'w'), v = Buffer.alloc(8); v.writeFloatLE(0.25, 0); v.writeFloatLE(-0.5, 4); fs.writeSync(fd, h); fs.writeSync(fd, v, 0, 8, 44 + size - 8); fs.closeSync(fd);
  const a = readWav(f); fs.rmSync(f); assert.equal(a.L.length, size / 8); assert.equal(a.L.at(-1), 0.25); assert.equal(a.R.at(-1), -0.5);
});
test('NVIDIA cards are recognised', () => {
  const two = parseSmi('NVIDIA GeForce GTX 1050, 591.44, 4096, 6.1\nNVIDIA GeForce RTX 4090, 591.44, 24564, 8.9'); assert.equal(two.index, 1); assert.equal(two.problem, null);
  assert.equal(parseSmi('NVIDIA GeForce RTX 4070, 591.44, 12282, 8.9\r\n').problem, null); assert.match(parseSmi('NVIDIA GeForce RTX 3060, 551.23, 12288, 8.6').problem, /driver 551.23 is too old/);
  assert.match(parseSmi('NVIDIA GeForce GTX 1080, 591.44, 8192, 6.1').problem, /too old for/); assert.equal(parseSmi(''), null); assert.equal(parseSmi(null), null);
});
test('NVIDIA pack: only the needed DLLs are unpacked, once', async () => {
  // Stored ZIP entries, written by hand.
  const zip = (files) => { const parts = [], cd = []; let at = 0; for (const [n, d] of Object.entries(files)) { const name = Buffer.from(n), raw = zlib.deflateRawSync(d), h = Buffer.alloc(30), c = Buffer.alloc(46); h.writeUInt32LE(0x04034b50); h.writeUInt16LE(8, 8); h.writeUInt32LE(raw.length, 18); h.writeUInt32LE(d.length, 22); h.writeUInt16LE(name.length, 26); c.writeUInt32LE(0x02014b50); c.writeUInt16LE(8, 10); c.writeUInt32LE(raw.length, 20); c.writeUInt32LE(d.length, 24); c.writeUInt16LE(name.length, 28); c.writeUInt32LE(at, 42); parts.push(h, name, raw); cd.push(c, name); at += 30 + name.length + raw.length; } const dir = Buffer.concat(cd), e = Buffer.alloc(22); e.writeUInt32LE(0x06054b50); e.writeUInt16LE(cd.length / 2, 10); e.writeUInt32LE(dir.length, 12); e.writeUInt32LE(at, 16); return Buffer.concat([...parts, dir, e]); };
  const body = zip({ 'runtimes/win-x64/native/onnxruntime.dll': Buffer.from('ort'.repeat(500)), 'runtimes/win-x64/native/onnxruntime_providers_tensorrt.dll': Buffer.from('no'), 'nvidia/bin/cublas64_13.dll': Buffer.from('blas'), 'readme.txt': Buffer.from('no') });
  const pack = { id: 'p', parts: [{ file: 'a.zip', url: 'x', size: body.length, sha256: crypto.createHash('sha256').update(body).digest('hex') }] }, root = path.join(tmp, 'nv'); let hits = 0; const fetchFn = async () => { hits++; return new Response(body); };
  await ensurePack(root, { pack, fetchFn }); await ensurePack(root, { pack, fetchFn }); assert.equal(hits, 1);
  assert.deepEqual(fs.readdirSync(path.join(root, 'p')).sort(), ['a.zip.done', 'cublas64_13.dll', 'onnxruntime.dll']); assert.equal(fs.readFileSync(path.join(root, 'p', 'onnxruntime.dll'), 'utf8'), 'ort'.repeat(500));
});
test('NVIDIA pack: an older pack only fetches the part it lacks', async () => {
  const root = path.join(tmp, 'nv2'), empty = Buffer.alloc(22); empty.writeUInt32LE(0x06054b50); const part = (file) => ({ file, url: file, size: 22, sha256: crypto.createHash('sha256').update(empty).digest('hex') }), urls = [], fetchFn = async (u) => { urls.push(u); return new Response(empty); };
  await ensurePack(root, { pack: { id: 'p', parts: [part('a')] }, fetchFn }); await ensurePack(root, { pack: { id: 'p', parts: [part('a'), part('b')] }, fetchFn }); assert.deepEqual(urls, ['a', 'b']);
});
test('a card that hangs falls back, and Cancel works while it is busy', async () => {
  const script = path.join(tmp, 'hang.cjs'); fs.writeFileSync(script, "process.stdout.write(Buffer.from([0])); process.stdin.resume(); setInterval(() => {}, 1000);");
  const [L, R] = song(5, 44100), trust = { has: () => true, add() {} }, gpu = (o) => ({ trust, open: (f, n) => openCuda(tmp, f, n, { helper: [process.execPath, script], ...o }) });
  const r = await separate(L, R, model, { gpu: gpu({ timeout: 1500 }), open: fake(four) }); assert.equal(r.device, 'cpu'); assert.match(r.reason, /did not answer/);
  const ctl = new AbortController(), t = Date.now(); setTimeout(() => ctl.abort(), 700); await assert.rejects(separate(L, R, model, { signal: ctl.signal, gpu: gpu({ signal: ctl.signal }), open: fake(four) }), { name: 'Cancelled' }); assert.ok(Date.now() - t < 6000);
});
test('card test: passes, reports wrong stems and reports a failing card', async () => {
  const good = async () => ({ async infer(x, y) { four.forEach((_, s) => { for (let i = 0; i < 2 * SEGMENT; i++) y[s * 2 * SEGMENT + i] = x[i] * 0.1 * (s + 1); }); return y; }, async release() {} }), wrong = async () => ({ async infer(x, y) { y.fill(0.1); return y; }, async release() {} }), dead = async () => { throw Object.assign(new Error('no'), { detail: 'CUDA failure 100' }); }, o = { openProcessor: fake(four) };
  const a = await testCard(model, good, o); assert.ok(a.ok && a.speed > 0 && a.difference < 1e-5); assert.equal((await testCard(model, wrong, o)).ok, false); assert.equal((await testCard(model, dead, o)).detail, 'CUDA failure 100');
});
test('render folder: created when missing, clear message when unusable', () => {
  const d = path.join(tmp, 'Neuer Ordner', 'Käse'); prepareFolder(d); assert.deepEqual(fs.readdirSync(d), []); const f = path.join(tmp, 'file'); fs.writeFileSync(f, ''); assert.throws(() => prepareFolder(path.join(f, 'x')), /cannot be used/);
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
  const w = fork(path.join(import.meta.dirname, '../engine/worker.js'), [path.join(tmp, 'cache'), path.join(tmp, 'm2')], { silent: true }); let n = 0; const wait = new Map(), prog = [];
  w.on('message', (m) => { if (m.progress) prog.push(m.progress.value); else if (m.id) { const p = wait.get(m.id); m.error ? p[1](new Error(m.error)) : p[0](m.result); } });
  const call = (method, args) => new Promise((a, b) => { wait.set(++n, [a, b]); w.send({ id: n, method, args }); });
  try {
    const t = await call('import', { file: src }); assert.equal(t.name, 'Song'); assert.equal(t.peaks.length, 3200);
    const settings = versionSettings('modern'), s = await call('solve', { wav: t.wav, analysis: t.analysis, settings }); assert.ok(Math.abs(s.lufs + 10) < 0.2);
    const e = await call('exportMaster', { track: t, settings, dir: tmp, format: 'wav24', rate: 48000, name: 'Song (Modern)' });
    await decodeTo(e.file, path.join(tmp, 'y.wav')); const b = readWav(path.join(tmp, 'y.wav')), m = measure(b.L, b.R, b.fs);
    assert.equal(b.fs, 48000); assert.ok(Math.abs(m.lufs + 10) < 0.25, String(m.lufs)); assert.ok(m.truePeak <= -0.98, String(m.truePeak)); assert.ok(prog.length > 0);
    const parts = [{ wav: t.wav, gain: 0.5, pan: 0 }, { wav: t.wav, gain: 0.5, pan: -1 }], k = readWav((await call('bounce', { parts, name: 'Mix', dir: tmp })).file);
    assert.ok(rms(k.L, L) < 1e-6); assert.ok(Math.abs(rms(k.R) - rms(R) / 2) < 1e-4);
    const x = await call('exportMix', { items: [{ name: 'Hot', parts: [{ wav: t.wav, gain: 9, pan: 0 }] }], dir: tmp, format: 'wav24' }); assert.ok(x.trimDb < -1);
    const loud = await call('exportMaster', { track: t, settings: versionSettings('impact'), dir: tmp, format: 'mp3', rate: 0, name: 'Loud' }); await decodeTo(loud.file, path.join(tmp, 'l.wav')); const lw = readWav(path.join(tmp, 'l.wav')); assert.ok(measure(lw.L, lw.R, lw.fs).truePeak <= -0.97, 'the MP3 itself keeps the ceiling');
    await assert.rejects(call('nope', {}), /Unknown job/); await assert.rejects(call('toString', {}), /Unknown job/);
  } finally { w.kill(); }
});
