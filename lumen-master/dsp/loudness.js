// ITU-R BS.1770-4 / EBU R128 loudness: integrated, short-term, momentary, range.
import { Biquad, lin2db } from './filters.js';
import { truePeakOf } from './fir.js';

export function kWeighting(fs) {
  const shelf = (() => {
    const f = 1681.974450955533, G = 3.999843853973347, Q = 0.7071752369554196;
    const K = Math.tan(Math.PI * f / fs), Vh = 10 ** (G / 20), Vb = Vh ** 0.4996667741545416, a0 = 1 + K / Q + K * K;
    return [(Vh + Vb * K / Q + K * K) / a0, 2 * (K * K - Vh) / a0, (Vh - Vb * K / Q + K * K) / a0, 2 * (K * K - 1) / a0, (1 - K / Q + K * K) / a0];
  })();
  const f = 38.13547087602444, Q = 0.5003270373238773, K = Math.tan(Math.PI * f / fs), a0 = 1 + K / Q + K * K;
  return [new Biquad(shelf), new Biquad([1, -2, 1, 2 * (K * K - 1) / a0, (1 - K / Q + K * K) / a0])];
}
export const powerToLufs = (p) => p > 0 ? -0.691 + 10 * Math.log10(p) : -Infinity;
const lufsToPower = (l) => 10 ** ((l + 0.691) / 10);

/** Streaming meter; collects K-weighted power per 100 ms. */
export class LoudnessMeter {
  constructor(fs) {
    this.k = kWeighting(fs); this.hop = Math.round(fs / 10); this.count = 0; this.acc = 0; this.hops = [];
    this.a = new Float64Array(4096); this.b = new Float64Array(4096);
  }
  process(L, R, n, offset = 0) {
    for (let s = 0; s < n; s += 4096) {
      const m = Math.min(4096, n - s), { a, b } = this;
      for (let i = 0; i < m; i++) { a[i] = L[offset + s + i]; b[i] = R[offset + s + i]; }
      this.k[0].process(a, b, a, b, m); this.k[1].process(a, b, a, b, m);
      for (let i = 0; i < m; i++) {
        this.acc += a[i] * a[i] + b[i] * b[i];
        if (++this.count === this.hop) { this.hops.push(this.acc / this.hop); this.acc = 0; this.count = 0; }
      }
    }
  }
  /** Mean power of the last `k` hops. */
  recent(k) {
    const h = this.hops, n = Math.min(k, h.length); if (!n) return -Infinity;
    let s = 0; for (let i = h.length - n; i < h.length; i++) s += h[i];
    return powerToLufs(s / n);
  }
  windows(k) {
    const h = this.hops, out = []; let s = 0;
    for (let i = 0; i < h.length; i++) { s += h[i]; if (i >= k) s -= h[i - k]; if (i >= k - 1) out.push(Math.max(0, s / k)); }
    return out;
  }
  integrated() {
    let w = this.windows(4);
    // Material shorter than one 400 ms block (one-shots, tiny loops): use what is there.
    if (!w.length) return this.count || this.hops.length ? powerToLufs((this.hops.reduce((a, b) => a + b * this.hop, 0) + this.acc) / (this.hops.length * this.hop + this.count)) : -Infinity;
    w = w.filter((p) => p > lufsToPower(-70)); if (!w.length) return -Infinity;
    const mean = (a) => a.reduce((x, y) => x + y, 0) / a.length;
    const gate = mean(w) * 0.1;
    return powerToLufs(mean(w.filter((p) => p > gate)));
  }
  range() {
    let w = this.windows(30).filter((p) => p > lufsToPower(-70)); if (w.length < 2) return 0;
    const gate = w.reduce((x, y) => x + y, 0) / w.length * 0.01;
    w = w.filter((p) => p > gate).sort((a, b) => a - b);
    const at = (q) => powerToLufs(w[Math.round((w.length - 1) * q)]);
    return at(0.95) - at(0.1);
  }
  maxOf(k) { const w = this.windows(k); return w.length ? powerToLufs(w.reduce((a, b) => Math.max(a, b), 0)) : this.integrated(); }
}

export function measure(L, R, fs) {
  const m = new LoudnessMeter(fs); m.process(L, R, L.length);
  return { lufs: m.integrated(), range: m.range(), shortMax: m.maxOf(30), momentaryMax: m.maxOf(4), truePeak: lin2db(truePeakOf([L, R])) };
}
