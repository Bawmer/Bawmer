// From analysis + knobs to a chain configuration, loudness solving and rendering.
import { design, responseDb, db2lin, lin2db } from './filters.js';
import { OCTAVES } from './analysis.js';
import { LoudnessMeter, measure } from './loudness.js';
import { MasterChain } from './chain.js';

export const VERSIONS = {
  open: { name: 'Open', hint: 'Dynamic and wide', loudness: -13, bass: 0, presence: 0, air: 15, width: 110, smooth: 25, glue: 15, warmth: 10, balance: 35, clip: 0 },
  modern: { name: 'Modern', hint: 'Balanced and polished', loudness: -10, bass: 10, presence: 10, air: 20, width: 108, smooth: 40, glue: 40, warmth: 25, balance: 50, clip: 35 },
  impact: { name: 'Impact', hint: 'Dense, loud, club-ready', loudness: -7.5, bass: 25, presence: 15, air: 15, width: 104, smooth: 45, glue: 65, warmth: 40, balance: 50, clip: 75 },
};
export const COMMON = { ceiling: -1, monoBass: 100 };
export const versionSettings = (id) => { const { name, hint, ...s } = VERSIONS[id]; return { ...COMMON, ...s, version: id }; };

/** Octave-band balance (dB, relative to the total) of a typical finished modern production. */
export const TARGET = [-9, -4.5, -6, -9, -11.5, -13, -15, -17.5, -21, -28];

const EQ_BANDS = OCTAVES.map((f, i) => i === 0 ? { type: 'lowshelf', f: 42, q: 0.7 } : i === OCTAVES.length - 1 ? { type: 'highshelf', f: 11500, q: 0.7 } : { type: 'peak', f, q: 1.1 });
const NOTHING = 22; // a band this far below target is absent on purpose, not quiet

/** Gains that make the summed bell/shelf curve hit `want` at every octave centre. */
export function fitEq(want, fs) {
  const n = want.length, M = want.map((_, r) => EQ_BANDS.map((b) => responseDb(design(b.type, fs, b.f, 1, b.q), fs, Math.min(OCTAVES[r], fs * 0.45))).concat(want[r]));
  for (let c = 0; c < n; c++) {
    let p = c; for (let r = c + 1; r < n; r++) if (Math.abs(M[r][c]) > Math.abs(M[p][c])) p = r;
    [M[c], M[p]] = [M[p], M[c]]; if (Math.abs(M[c][c]) < 1e-6) M[c][c] = 1e-6;
    for (let r = 0; r < n; r++) if (r !== c) { const k = M[r][c] / M[c][c]; for (let j = c; j <= n; j++) M[r][j] -= k * M[c][j]; }
  }
  return M.map((row, i) => Math.max(-7, Math.min(7, row[n] / row[i])));
}

export function tonalCorrection(analysis, balance, reference) {
  const goal = reference ? reference.octaves : TARGET, max = reference ? 6 : 4;
  const diff = analysis.octaves.map((v, i) => v == null || goal[i] == null || goal[i] - v > NOTHING ? null : goal[i] - v);
  // Overall level is the gain stage's job; only the shape matters here.
  const mid = diff.slice(2, 8).filter((v) => v != null), mean = mid.length ? mid.reduce((a, b) => a + b, 0) / mid.length : 0;
  return diff.map((v) => { if (v == null) return 0; const d = (v - mean) * balance / 100; return Math.max(-max, Math.min(max, d)); });
}

export function buildConfig(analysis, s, reference = null, gain = 0) {
  const fs = analysis.fs, inGain = isFinite(analysis.lufs) ? -18 - analysis.lufs : 0;
  const corr = fitEq(tonalCorrection(analysis, s.balance, reference), fs);
  const slope = s.glue / 100 * 0.55; // up to about 2.2:1
  return {
    inGain, gain, ceiling: s.ceiling, smooth: s.smooth / 100, width: s.width / 100, warmth: s.warmth / 100, monoBass: s.monoBass,
    clip: s.clip <= 0 ? 12 : 4 - s.clip / 100 * 3.5,
    eq: [
      ...EQ_BANDS.map((b, i) => ({ ...b, g: corr[i] })),
      { type: 'lowshelf', f: 95, q: 0.7, g: s.bass * 0.06 },
      { type: 'peak', f: 3000, q: 0.7, g: s.presence * 0.045 },
      { type: 'highshelf', f: 10500, q: 0.7, g: s.air * 0.06 },
    ],
    // Thresholds follow the music; make-up holds the average level so glue does not change the tone.
    glue: analysis.bands.map((b) => ({ thr: b + inGain - 2, slope, makeup: 2 * slope })),
  };
}

/** Up to `count` windows spread over the gated (audible) part, so solving does not need the whole song. */
function excerpts(L, R, fs, count = 7, seconds = 4) {
  const w = Math.round(seconds * fs); if (L.length <= w * count) return [[0, L.length]];
  const parts = []; for (let s = 0; s + w <= L.length; s += w) { let e = 0; for (let i = s; i < s + w; i += 7) e += L[i] * L[i] + R[i] * R[i]; parts.push([s, e]); }
  parts.sort((a, b) => b[1] - a[1]);
  const usable = parts.filter((p) => p[1] > parts[0][1] * 0.1), out = new Set(); // same −10 dB idea as the LUFS gate
  for (let i = 0; i < count; i++) out.add(usable[Math.round(i * (usable.length - 1) / (count - 1))][0]);
  return [...out].sort((a, b) => a - b).map((s) => [s, s + w]);
}

/** Finds the gain that reaches the loudness target. Returns the config and what it will measure. */
export function solve(L, R, analysis, settings, reference = null) {
  const fs = analysis.fs, base = buildConfig(analysis, settings, reference);
  if (!isFinite(analysis.lufs)) return { config: { ...base, inGain: 0 }, lufs: -Infinity, reduction: 0 };
  const segs = excerpts(L, R, fs).map(([a, b]) => {
    const l = Float64Array.from(L.subarray(a, b)), r = Float64Array.from(R.subarray(a, b));
    new MasterChain(fs, base, 'pre').process(l, r, l.length); return [l, r];
  });
  const lufsOf = (list) => { const m = new LoudnessMeter(fs); for (const [l, r] of list) m.process(l, r, l.length); return m.integrated(); };
  // How the excerpts relate to the whole song, measured on the untouched mix.
  const bias = analysis.lufs - lufsOf(excerpts(L, R, fs).map(([a, b]) => [L.subarray(a, b), R.subarray(a, b)]));
  let reduction = 0;
  const run = (gain) => {
    const config = { ...base, gain }; let gr = 0, n = 0;
    const out = segs.map(([l, r]) => {
      const a = l.slice(), b = r.slice(), c = new MasterChain(fs, config, 'post');
      for (let i = 0; i < a.length; i += 1024) { c.process(a, b, Math.min(1024, a.length - i), i); gr += c.reductionDb; n++; }
      return [a, b];
    });
    reduction = gr / n; return lufsOf(out) + bias;
  };
  const max = 30; let gain = Math.min(max, settings.loudness - (lufsOf(segs) + bias)), lufs = run(gain), g0 = gain, l0 = lufs;
  for (let i = 0; i < 5 && Math.abs(settings.loudness - lufs) > 0.08; i++) {
    const slope = i && Math.abs(gain - g0) > 1e-3 ? Math.max(0.25, Math.min(1.2, (lufs - l0) / (gain - g0))) : 0.8;
    g0 = gain; l0 = lufs; gain = Math.min(max, gain + (settings.loudness - lufs) / slope);
    if (gain === g0) break; lufs = run(gain);
  }
  return { config: { ...base, gain }, lufs, reduction };
}

/**
 * Renders a master of exactly the input length. `loop` runs the chain "around the corner" so a loop
 * still repeats without a click. onProgress gets 0..1.
 */
export function render(L, R, fs, config, { loop = false, onProgress } = {}) {
  const chain = new MasterChain(fs, config), n = L.length, lat = chain.latency;
  const pre = loop ? Math.ceil(2 * fs / n) * n : 0, total = pre + n + lat, outL = new Float32Array(n), outR = new Float32Array(n);
  const B = 4096, a = new Float64Array(B), b = new Float64Array(B);
  for (let s = 0; s < total; s += B) {
    const m = Math.min(B, total - s);
    for (let i = 0; i < m; i++) { let p = s + i - pre; if (loop) p = ((p % n) + n) % n; const ok = p >= 0 && p < n; a[i] = ok ? L[p] : 0; b[i] = ok ? R[p] : 0; }
    chain.process(a, b, m);
    for (let i = 0; i < m; i++) { const p = s + i - pre - lat; if (p >= 0 && p < n) { outL[p] = a[i]; outR[p] = b[i]; } }
    if (onProgress && (s / B) % 64 === 0) onProgress(s / total);
  }
  return [outL, outR];
}

/** Full-quality render: corrects the solved gain on the real result, then guarantees the ceiling. */
export function renderMaster(L, R, analysis, settings, reference, { loop, onProgress = () => {} } = {}) {
  const plan = solve(L, R, analysis, settings, reference); let config = plan.config, fs = analysis.fs;
  let out = render(L, R, fs, config, { loop, onProgress: (p) => onProgress(p * 0.45) }), m = measure(out[0], out[1], fs);
  const miss = settings.loudness - m.lufs;
  if (isFinite(miss) && Math.abs(miss) > 0.15 && config.gain < 30) {
    config = { ...config, gain: Math.min(30, config.gain + Math.max(-3, Math.min(3, miss * 1.15))) };
    out = render(L, R, fs, config, { loop, onProgress: (p) => onProgress(0.5 + p * 0.45) }); m = measure(out[0], out[1], fs);
  }
  if (m.truePeak > settings.ceiling) {
    const g = db2lin(settings.ceiling - m.truePeak - 0.005);
    for (const c of out) for (let i = 0; i < c.length; i++) c[i] *= g;
    m = { ...m, lufs: m.lufs + lin2db(g), truePeak: m.truePeak + lin2db(g) };
  }
  return { L: out[0], R: out[1], measured: m, config };
}
