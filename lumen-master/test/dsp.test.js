import test from 'node:test';
import assert from 'node:assert/strict';
import { measure } from '../dsp/loudness.js';
import { analyze, OCTAVES } from '../dsp/analysis.js';
import { MasterChain } from '../dsp/chain.js';
import { HalfBand2x } from '../dsp/fir.js';
import { responseDb, design, db2lin } from '../dsp/filters.js';
import { VERSIONS, versionSettings, buildConfig, renderMaster, render, solve, fitEq, tonalCorrection } from '../dsp/master.js';
import { song } from './material.js';

const FS = 44100;
const sine = (f, amp, sec, fs = FS) => Float32Array.from({ length: Math.round(sec * fs) }, (_, i) => amp * Math.sin(2 * Math.PI * f * i / fs));
const neutral = (a, o = {}) => ({ ...buildConfig(a, { ...versionSettings('open'), bass: 0, presence: 0, air: 0, width: 100, smooth: 0, glue: 0, warmth: 0, balance: 0, clip: 0, monoBass: 0, ceiling: 0 }), inGain: 0, ...o });

for (const fs of [44100, 48000, 96000]) test(`BS.1770: stereo 1 kHz sine at -23 dBFS reads -23 LUFS (${fs})`, () => {
  const s = sine(997, db2lin(-23), 10, fs), m = measure(s, s, fs);
  assert.ok(Math.abs(m.lufs + 23) < 0.05, String(m.lufs)); assert.ok(Math.abs(m.truePeak + 23) < 0.05, String(m.truePeak));
});
test('relative gate ignores quiet passages', () => {
  const loud = sine(997, db2lin(-20), 10), quiet = sine(997, db2lin(-50), 10), all = new Float32Array(loud.length * 2);
  all.set(loud); all.set(quiet, loud.length); assert.ok(Math.abs(measure(all, all, FS).lufs + 20) < 0.15);
});
test('true peak finds inter-sample overs', () => {
  // fs/4 with 45° phase: samples at 0.707, the waveform reaches 1.0.
  const s = Float32Array.from({ length: FS }, (_, i) => Math.sin(Math.PI / 2 * i + Math.PI / 4)); 
  assert.ok(Math.abs(measure(s, s, FS).truePeak) < 0.3, String(measure(s, s, FS).truePeak));
});
test('oversampler is transparent with 47 samples latency', () => {
  const h = new HalfBand2x(), x = Float64Array.from({ length: 4000 }, (_, i) => Math.sin(i * 0.31) * 0.5 + Math.sin(i * 1.9) * 0.3), y = x.slice();
  h.process(y, y.length, (v) => v); let e = 0; for (let i = 200; i < 4000; i++) e = Math.max(e, Math.abs(y[i] - x[i - 47])); assert.ok(e < 2e-4, String(e));
});
test('neutral chain: flat magnitude, reported latency is right', () => {
  const [L, R] = song(4, FS), a = analyze(L, R, FS), cfg = neutral(a, { gain: -20 }), [oL] = render(L, R, FS, cfg);
  const b = analyze(...render(L, R, FS, cfg), FS);
  OCTAVES.forEach((f, i) => { if (f > 40) assert.ok(Math.abs(a.octaves[i] - b.octaves[i]) < 0.35, f + ' Hz ' + (a.octaves[i] - b.octaves[i])); });
  const imp = new Float32Array(8000); imp[4000] = 0.1; const [o] = render(imp, imp, FS, cfg);
  let k = 0; for (let i = 0; i < o.length; i++) if (Math.abs(o[i]) > Math.abs(o[k])) k = i; assert.ok(Math.abs(k - 4000) <= 1, String(k)); assert.equal(oL.length, L.length);
});
test('EQ solver hits the requested curve', () => {
  const want = [1, -2, 1.5, 0, -1, 2, 0.5, -1, 1, 2], g = fitEq(want, FS);
  const types = buildConfig(analyze(...song(2, FS), FS), versionSettings('open')).eq;
  OCTAVES.forEach((f, r) => { const got = g.reduce((s, x, i) => s + responseDb(design(types[i].type, FS, types[i].f, x, types[i].q), FS, f), 0); assert.ok(Math.abs(got - want[r]) < 0.4, f + ' ' + got); });
});
test('tonal correction leaves absent bands alone', () => {
  const s = sine(100, 0.3, 3), a = analyze(s, s, FS); const c = tonalCorrection(a, 100); assert.equal(c[9], 0); assert.equal(c[7], 0);
});
for (const id of Object.keys(VERSIONS)) test(`master "${id}": loudness target and true-peak ceiling are met`, () => {
  const [L, R] = song(24, FS), a = analyze(L, R, FS), s = versionSettings(id), t = Date.now(), r = renderMaster(L, R, a, s, null), m = measure(r.L, r.R, FS);
  console.log(id, m.lufs.toFixed(2), 'LUFS', m.truePeak.toFixed(2), 'dBTP', Date.now() - t, 'ms');
  assert.ok(m.truePeak <= s.ceiling + 0.01, String(m.truePeak)); assert.ok(Math.abs(m.lufs - s.loudness) < 0.3, String(m.lufs));
  assert.equal(r.L.length, L.length); assert.ok(r.L.every(Number.isFinite));
});
test('solver prediction matches the real render', () => {
  const [L, R] = song(60, FS), a = analyze(L, R, FS), p = solve(L, R, a, versionSettings('modern')), [x, y] = render(L, R, FS, p.config);
  assert.ok(Math.abs(measure(x, y, FS).lufs - p.lufs) < 0.6, `${measure(x, y, FS).lufs} vs ${p.lufs}`);
});
test('reference match moves the spectrum towards the reference', () => {
  const [L, R] = song(12, FS), a = analyze(L, R, FS), ref = { ...a, octaves: a.octaves.map((v, i) => v + (i - 5) * 0.8) };
  const s = { ...versionSettings('open'), balance: 100, loudness: -18, air: 0, smooth: 0, glue: 0, warmth: 0 }, r = renderMaster(L, R, a, s, ref), b = analyze(r.L, r.R, FS);
  const dist = (x) => { const d = x.octaves.slice(1, 9).map((v, i) => v - ref.octaves[i + 1]), m = d.reduce((p, q) => p + q) / 8; return d.reduce((e, v) => e + (v - m) ** 2, 0); }; // shape, not level
  assert.ok(dist(b) < dist(a) * 0.25, `${dist(a)} → ${dist(b)}`);
});
test('loop mode: same length and no step at the loop point', () => {
  const n = FS * 2, f = 55, L = Float32Array.from({ length: n }, (_, i) => 0.4 * Math.sin(2 * Math.PI * f * i / FS + 1)), a = analyze(L, L, FS);
  const step = (x) => Math.abs((x[0] - x[n - 1]) - (x[1] - x[0]));
  const lp = renderMaster(L, L, a, versionSettings('modern'), null, { loop: true }), no = renderMaster(L, L, a, versionSettings('modern'), null, {});
  assert.equal(lp.L.length, n); assert.ok(step(lp.L) < 0.002, String(step(lp.L))); assert.ok(step(no.L) > step(lp.L) * 3);
});
test('knob moves while playing do not click', () => {
  const s = sine(200, 0.2, 2), a = analyze(s, s, FS), c = new MasterChain(FS, neutral(a)), l = s.slice(), r = s.slice();
  let worst = 0, prev = 0; for (let i = 0; i + 128 <= l.length; i += 128) { if (i === 128 * 300) c.setConfig(neutral(a, { gain: 6 })); c.process(l, r, 128, i); }
  for (let i = 1; i < l.length - 128; i++) { worst = Math.max(worst, Math.abs(l[i] - 2 * (l[i - 1]) + prev)); prev = l[i - 1]; } assert.ok(worst < 0.01, String(worst));
});
test('silence, one-shots and mono survive', () => {
  const z = new Float32Array(FS), a = analyze(z, z, FS), r = renderMaster(z, z, a, versionSettings('impact'), null); assert.ok(r.L.every((v) => v === 0)); assert.ok(a.notes[0].includes('silent'));
  const k = sine(60, 0.8, 0.15), b = analyze(k, k, FS), q = renderMaster(k, k, b, versionSettings('modern'), null); assert.equal(q.L.length, k.length); assert.ok(q.L.every(Number.isFinite)); assert.ok(q.measured.truePeak <= -1 + 0.01);
});
test('problems in the mix are reported', () => {
  const [L, R] = song(6, FS), c = (x) => x.map((v) => Math.max(-0.99, Math.min(0.99, v * 12))); assert.match(analyze(c(L), c(R), FS).notes.join(), /clipped/);
  assert.match(analyze(L, L.map((v) => -v), FS).notes.join(), /mono/); assert.doesNotMatch(analyze(L, R, FS).notes.join(), /clipped/);
});
