// Whole-file analysis: loudness, long-term spectrum, stereo image, problems worth telling the user about.
import { measure } from './loudness.js';
import { lin2db } from './filters.js';

export const OCTAVES = [31.5, 63, 125, 250, 500, 1000, 2000, 4000, 8000, 16000];
/** Glue compressor crossovers; the per-band levels below use the same split. */
export const CROSSOVERS = [140, 3000];
const N = 8192;

export function fft(re, im) {
  const n = re.length;
  for (let i = 1, j = 0; i < n; i++) {
    let bit = n >> 1; for (; j & bit; bit >>= 1) j ^= bit; j ^= bit;
    if (i < j) { let t = re[i]; re[i] = re[j]; re[j] = t; t = im[i]; im[i] = im[j]; im[j] = t; }
  }
  for (let len = 2; len <= n; len <<= 1) {
    const h = len >> 1, step = -2 * Math.PI / len;
    for (let k = 0; k < h; k++) {
      const c = Math.cos(step * k), s = Math.sin(step * k);
      for (let i = k; i < n; i += len) {
        const j = i + h, xr = re[j] * c - im[j] * s, xi = re[j] * s + im[j] * c;
        re[j] = re[i] - xr; im[j] = im[i] - xi; re[i] += xr; im[i] += xi;
      }
    }
  }
}

function longTermSpectrum(L, R, fs) {
  const win = new Float64Array(N); for (let i = 0; i < N; i++) win[i] = 0.5 - 0.5 * Math.cos(2 * Math.PI * i / N);
  const len = L.length, hop = Math.max(N / 2, Math.floor((len - N) / 1500)), frames = [];
  for (let s = 0; s === 0 || s + N <= len; s += hop) {
    const re = new Float64Array(N), im = new Float64Array(N); let e = 0;
    for (let i = 0; i < N && s + i < len; i++) { const l = L[s + i], r = R[s + i]; e += l * l + r * r; re[i] = l * win[i]; im[i] = r * win[i]; }
    if (e < 1e-10 * N) continue;
    fft(re, im);
    const p = new Float32Array(N / 2);
    // L and R travel as real/imaginary part; |Z[k]|² + |Z[-k]|² = 2(|L|² + |R|²).
    for (let k = 1; k < N / 2; k++) p[k] = (re[k] ** 2 + im[k] ** 2 + re[N - k] ** 2 + im[N - k] ** 2) / 2;
    frames.push({ e, p });
  }
  const psd = new Float64Array(N / 2); if (!frames.length) return psd;
  const max = frames.reduce((m, f) => Math.max(m, f.e), 0), used = frames.filter((f) => f.e > max * 0.01);
  for (const f of used) for (let k = 0; k < N / 2; k++) psd[k] += f.p[k];
  const norm = 2 / (N * N * 0.375) / used.length / 2; // → mean square per bin, averaged over the two channels
  for (let k = 0; k < N / 2; k++) psd[k] *= norm;
  return psd;
}

export function analyze(L, R, fs) {
  const loud = measure(L, R, fs), psd = longTermSpectrum(L, R, fs), hz = fs / N;
  const band = (lo, hi) => {
    let s = 0; const a = Math.max(1, lo / hz), b = Math.min(N / 2 - 1, hi / hz);
    for (let k = Math.floor(a); k <= Math.ceil(b); k++) s += psd[k] * Math.max(0, Math.min(k + 0.5, b) - Math.max(k - 0.5, a));
    return 10 * Math.log10(Math.max(s, 1e-14));
  };
  const total = band(20, fs / 2);
  const curve = []; for (let f = 25; f < Math.min(20000, fs * 0.47); f *= 2 ** (1 / 6)) curve.push([f, band(f * 2 ** (-1 / 12), f * 2 ** (1 / 12)) - total]);
  let mm = 0, ss = 0, lr = 0, ll = 0, rr = 0, dc = 0, peak = 0, clipped = 0, run = 0;
  for (let i = 0; i < L.length; i++) {
    const l = L[i], r = R[i], m = (l + r) / 2, s = (l - r) / 2;
    mm += m * m; ss += s * s; lr += l * r; ll += l * l; rr += r * r; dc += m;
    const a = Math.max(Math.abs(l), Math.abs(r));
    if (a > peak) { peak = a; clipped = 0; run = 0; }
    // Flat-topped audio sits on its own maximum for several samples in a row.
    if (a >= peak * 0.9999 && a > 0.5) { if (++run === 3) clipped++; } else run = 0;
  }
  const n = Math.max(1, L.length), rms = lin2db(Math.sqrt((ll + rr) / 2 / n));
  let cutoff = 0; const floor = band(2000, 4000) - 65;
  for (const [f] of curve) if (band(f * 0.94, f * 1.06) > floor) cutoff = f;
  const a = {
    fs, length: L.length, duration: L.length / fs, ...loud, total,
    octaves: OCTAVES.map((f) => f > fs * 0.45 ? null : band(f / Math.SQRT2, Math.min(f * Math.SQRT2, fs * 0.49)) - total),
    bands: [band(20, CROSSOVERS[0]), band(...CROSSOVERS), band(CROSSOVERS[1], fs / 2)],
    curve, peak: lin2db(peak), rms, crest: lin2db(peak) - rms, dc: dc / n,
    correlation: ll && rr ? lr / Math.sqrt(ll * rr) : 1, sideRatio: ss > 0 ? 10 * Math.log10(ss / Math.max(mm, 1e-20)) : -120, clipped, cutoff,
  };
  a.notes = notes(a);
  return a;
}

function notes(a) {
  const out = [];
  if (!isFinite(a.lufs)) return ['This file is silent.'];
  if (a.clipped > 20) out.push('The mix is clipped. Export it again with the limiter off and peaks below 0 dB.');
  else if (a.crest < 8 && a.lufs > -11) out.push('The mix already sounds limited. Bypass limiters on your mix bus for a better master.');
  if (a.correlation < 0) out.push('Left and right cancel each other out in mono. Check phase and stereo wideners.');
  if (a.cutoff && a.cutoff < 16500 && a.fs >= 44100) out.push('No energy above ' + Math.round(a.cutoff / 1000) + ' kHz. This looks like a lossy file or a dark source.');
  if (Math.abs(a.dc) > 0.005) out.push('DC offset found. It is removed in the master.');
  return out;
}
