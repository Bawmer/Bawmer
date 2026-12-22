// Windowed-sinc helpers: 2x half-band oversampler and 4x true-peak interpolation.
function bessel(x) { let s = 1, t = 1; for (let k = 1; k < 40; k++) { t *= (x / (2 * k)) ** 2; s += t; } return s; }
const kaiser = (i, n, beta) => bessel(beta * Math.sqrt(Math.max(0, 1 - (2 * i / (n - 1) - 1) ** 2))) / bessel(beta);

const HB = 95, HC = 47, HT = 48; // half-band length, centre, non-trivial taps
export const OVERSAMPLE_LATENCY = 47;
const hbTaps = (() => {
  const h = new Float64Array(HT); let sum = 0;
  for (let j = 0; j < HT; j++) {
    const x = (2 * j - HC) / 2;
    h[j] = 0.5 * Math.sin(Math.PI * x) / (Math.PI * x) * kaiser(2 * j, HB, 8);
    sum += h[j];
  }
  for (let j = 0; j < HT; j++) h[j] *= 0.5 / sum;
  return h;
})();

/** One channel, 2x oversampling around a memoryless shaper. Latency: 47 samples, linear phase. */
export class HalfBand2x {
  constructor() {
    this.x = new Float64Array(HT * 2); this.e = new Float64Array(HT * 2); this.o = new Float64Array(32);
    this.p = 0; this.q = 0;
  }
  process(buf, n, shaper) {
    const { x, e, o } = this; let { p, q } = this;
    for (let i = 0; i < n; i++) {
      p = p === 0 ? HT - 1 : p - 1;
      x[p] = x[p + HT] = buf[i];
      let a = 0;
      for (let j = 0, k = HT - 1; j < HT / 2; j++, k--) a += hbTaps[j] * (x[p + j] + x[p + k]);
      const even = shaper(2 * a, i), odd = shaper(x[p + 23], i);
      const read = o[(q + 32 - 24) & 31]; o[q] = odd; q = (q + 1) & 31;
      e[p] = e[p + HT] = even;
      let y = 0;
      for (let j = 0, k = HT - 1; j < HT / 2; j++, k--) y += hbTaps[j] * (e[p + j] + e[p + k]);
      buf[i] = y + 0.5 * read;
    }
    this.p = p; this.q = q;
  }
}

const TP = 12;
export const TRUE_PEAK_LATENCY = 6;
const tpTaps = (() => {
  const out = [];
  for (let ph = 1; ph < 4; ph++) {
    const h = new Float64Array(TP); let sum = 0;
    for (let j = 0; j < TP; j++) {
      const t = j - TRUE_PEAK_LATENCY + ph / 4;
      h[j] = Math.sin(Math.PI * t) / (Math.PI * t) * kaiser(j + ph / 4, TP + 1, 5);
      sum += h[j];
    }
    for (let j = 0; j < TP; j++) h[j] /= sum;
    out.push(h);
  }
  return out;
})();

/** Inter-sample peak estimate (4x). push(x) returns the peak around the sample pushed 6 calls ago. */
export class TruePeak {
  constructor() { this.x = new Float64Array(TP * 2); this.p = 0; }
  push(v) {
    const x = this.x; const p = this.p = this.p === 0 ? TP - 1 : this.p - 1;
    x[p] = x[p + TP] = v;
    let m = Math.abs(x[p + TRUE_PEAK_LATENCY]);
    for (let ph = 0; ph < 3; ph++) {
      const h = tpTaps[ph]; let s = 0;
      for (let j = 0; j < TP; j++) s += h[j] * x[p + j];
      if (s < 0) s = -s;
      if (s > m) m = s;
    }
    return m;
  }
}
export function truePeakOf(channels) {
  let m = 0;
  for (const c of channels) {
    const t = new TruePeak();
    for (let i = 0; i < c.length; i++) { const v = t.push(c[i]); if (v > m) m = v; }
    for (let i = 0; i < TP; i++) { const v = t.push(0); if (v > m) m = v; }
  }
  return m;
}
