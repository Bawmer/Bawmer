// The mastering chain. The same class runs in the live preview (AudioWorklet) and in the export.
//
//   normalise → 20 Hz HP → tonal EQ → smoothing (dynamic EQ) → 3-band glue → mono bass / width
//   → [2x oversampled: warmth → loudness gain → soft clip] → look-ahead true-peak limiter
import { Biquad, design, db2lin } from './filters.js';
import { HalfBand2x, TruePeak, OVERSAMPLE_LATENCY, TRUE_PEAK_LATENCY } from './fir.js';
import { CROSSOVERS } from './analysis.js';

const CTRL = 16; // samples between gain-computer updates
const BLOCK = 128;
const ln10_20 = Math.LN10 / 20;

class Limiter {
  constructor(fs) {
    this.W = Math.max(16, Math.round(fs * 0.003)); this.fs = fs;
    this.latency = this.W - 1 + TRUE_PEAK_LATENCY;
    this.dL = new Float64Array(this.latency); this.dR = new Float64Array(this.latency); this.dp = 0;
    this.tL = new TruePeak(); this.tR = new TruePeak();
    this.qi = new Float64Array(this.W + 1); this.qv = new Float64Array(this.W + 1); this.qh = 0; this.qn = 0; this.t = 0;
    this.box = new Float64Array(this.W).fill(1); this.bp = 0; this.sum = this.W;
    this.env = 1; this.avg = 0; this.reduction = 1;
  }
  process(L, R, n, ceiling) {
    const { W, qi, qv, box, dL, dR, latency, fs } = this, cap = W + 1; let min = 1;
    for (let i = 0; i < n; i++) {
      const a = this.tL.push(L[i]), b = this.tR.push(R[i]), pk = a > b ? a : b, need = pk > ceiling ? ceiling / pk : 1;
      // Sliding minimum over W samples (monotonic queue).
      while (this.qn && qv[(this.qh + this.qn - 1) % cap] >= need) this.qn--;
      const tail = (this.qh + this.qn) % cap; qi[tail] = this.t; qv[tail] = need; this.qn++;
      if (qi[this.qh] <= this.t - W) { this.qh = (this.qh + 1) % cap; this.qn--; }
      this.t++;
      const low = qv[this.qh];
      // Release slows down when the limiter is working all the time: less pumping, less bass distortion.
      this.avg += ((1 - this.env) - this.avg) * (1 / (0.4 * fs));
      if (low < this.env) this.env = low;
      else this.env += (low - this.env) / (fs * (0.035 + Math.min(0.35, this.avg * 1.2)));
      // Averaging over the same window reaches full reduction exactly when the peak leaves the delay line.
      this.sum += this.env - box[this.bp]; box[this.bp] = this.env; if (++this.bp === W) this.bp = 0;
      const g = this.sum / W, x = dL[this.dp], y = dR[this.dp];
      dL[this.dp] = L[i]; dR[this.dp] = R[i]; if (++this.dp === latency) this.dp = 0;
      L[i] = x * g; R[i] = y * g; if (g < min) min = g;
    }
    this.reduction = min;
  }
}

/** Dynamic band cut: takes a band down when it sticks out against the whole signal. */
class Smoother {
  constructor(fs, f, q, normal) {
    this.bp = new Biquad(design('bandpass', fs, f, 0, q)); this.normal = normal;
    this.bL = new Float64Array(BLOCK); this.bR = new Float64Array(BLOCK);
    const c = (ms) => 1 - Math.exp(-CTRL / (fs * ms / 1000));
    this.att = c(4); this.rel = c(80); this.slow = c(300); this.band = 0; this.full = 0; this.g = 0; this.dg = 0; this.k = 0; this.eb = 0; this.ef = 0;
  }
  process(L, R, n, amount) {
    const { bL, bR } = this; this.bp.process(L, R, bL, bR, n);
    for (let i = 0; i < n; i++) {
      this.eb += bL[i] * bL[i] + bR[i] * bR[i]; this.ef += L[i] * L[i] + R[i] * R[i];
      if (++this.k === CTRL) {
        const b = this.eb / CTRL, f = this.ef / CTRL; this.k = this.eb = this.ef = 0;
        this.band += (b - this.band) * (b > this.band ? this.att : this.rel); this.full += (f - this.full) * this.slow;
        const over = this.full > 1e-9 ? 10 * Math.log10((this.band + 1e-12) / this.full) - this.normal : 0;
        const cut = over > 0 ? Math.min(7, over * 0.7) * amount : 0;
        this.dg = (Math.exp(-cut * ln10_20) - 1 - this.g) / CTRL;
      }
      this.g += this.dg; L[i] += this.g * bL[i]; R[i] += this.g * bR[i];
    }
  }
}

class GlueBand {
  constructor(fs, attack, release) {
    const c = (ms) => 1 - Math.exp(-CTRL / (fs * ms / 1000));
    this.att = c(attack); this.rel = c(release); this.rms = c(12); this.p = 0; this.gr = 0; this.g = 1; this.dg = 0; this.k = 0; this.e = 0;
  }
  process(L, R, n, thr, slope, makeup) {
    for (let i = 0; i < n; i++) {
      this.e += L[i] * L[i] + R[i] * R[i];
      if (++this.k === CTRL) {
        this.p += (this.e / (2 * CTRL) - this.p) * this.rms; this.k = this.e = 0;
        const over = 10 * Math.log10(this.p + 1e-12) - thr, knee = 6;
        const c = over <= -knee / 2 ? 0 : over >= knee / 2 ? over * slope : slope * (over + knee / 2) ** 2 / (2 * knee);
        this.gr += (c - this.gr) * (c > this.gr ? this.att : this.rel);
        this.dg = (Math.exp((makeup - this.gr) * ln10_20) - this.g) / CTRL;
      }
      this.g += this.dg; L[i] *= this.g; R[i] *= this.g;
    }
  }
}

export class MasterChain {
  /** @param stage 'all', or 'pre' / 'post' to run only the part before / from the loudness stage (gain solving). */
  constructor(fs, config, stage = 'all') {
    this.fs = fs; this.stage = stage;
    this.eq = config.eq.map(() => new Biquad());
    this.hp = [new Biquad(design('highpass', fs, 20, 0, 0.707))];
    this.smooth = [new Smoother(fs, 3600, 0.9, -13), new Smoother(fs, Math.min(8200, fs * 0.4), 1, -17)];
    const [f1, f2] = CROSSOVERS, two = (t, f) => [new Biquad(design(t, fs, f)), new Biquad(design(t, fs, f))];
    this.lp1 = two('lowpass', f1); this.hp1 = two('highpass', f1); this.lp2 = two('lowpass', f2); this.hp2 = two('highpass', f2);
    this.ap = new Biquad(design('allpass', fs, f2)); // keeps the low band in phase with the upper split
    this.glue = [new GlueBand(fs, 30, 220), new GlueBand(fs, 18, 160), new GlueBand(fs, 8, 110)];
    this.side = new Biquad(); this.os = [new HalfBand2x(), new HalfBand2x()]; this.dc = [0, 0, 0, 0];
    this.limiter = new Limiter(fs); this.latency = stage === 'pre' ? 0 : OVERSAMPLE_LATENCY + this.limiter.latency;
    this.t = Array.from({ length: 6 }, () => new Float64Array(BLOCK));
    this.L = new Float64Array(BLOCK); this.R = new Float64Array(BLOCK);
    this.target = config; this.cur = null; this.gA = 1; this.gB = 1; this._apply(structuredCloneLite(config), true);
  }
  setConfig(config) { this.target = config; }

  _apply(c, force) {
    const fs = this.fs, old = this.cur;
    c.eq.forEach((e, i) => { if (force || e.g !== old.eq[i].g) this.eq[i].set(design(e.type, fs, e.f, e.g, e.q)); });
    if (force || c.monoBass !== old.monoBass) this.side.set(c.monoBass > 0 ? design('highpass', fs, c.monoBass, 0, 0.707) : [1, 0, 0, 0, 0]);
    this.cur = c;
  }
  /** Glide towards the target so knobs can be moved while playing. */
  _glide() {
    const t = this.target, c = this.cur; if (c === t) return;
    let moving = false; const n = structuredCloneLite(t);
    const go = (a, b) => { if (Math.abs(b - a) < 1e-3) return b; moving = true; return a + (b - a) * 0.12; };
    n.eq.forEach((e, i) => { e.g = go(c.eq[i].g, e.g); });
    for (const k of ['inGain', 'smooth', 'width', 'warmth', 'gain', 'clip', 'ceiling']) n[k] = go(c[k], t[k]);
    n.glue.forEach((g, i) => { for (const k of ['thr', 'slope', 'makeup']) g[k] = go(c.glue[i][k], g[k]); });
    this._apply(moving ? n : t, false);
  }

  /** In-place on Float32/Float64 arrays. */
  process(outL, outR, n, offset = 0) {
    for (let s = 0; s < n; s += BLOCK) {
      const m = Math.min(BLOCK, n - s), { L, R } = this, o = offset + s;
      for (let i = 0; i < m; i++) { L[i] = outL[o + i]; R[i] = outR[o + i]; }
      this._block(L, R, m);
      for (let i = 0; i < m; i++) { outL[o + i] = L[i]; outR[o + i] = R[i]; }
    }
  }
  _block(L, R, n) {
    this._glide(); const c = this.cur;
    if (this.stage !== 'post') this._pre(L, R, n, c);
    if (this.stage !== 'pre') this._post(L, R, n, c);
  }
  _pre(L, R, n, c) {
    const g1 = db2lin(c.inGain), g0 = this.preGain ?? g1; this.preGain = g1;
    for (let i = 0; i < n; i++) { const g = g0 + (g1 - g0) * i / n; L[i] *= g; R[i] *= g; }
    this.hp[0].process(L, R, L, R, n);
    for (let i = 0; i < this.eq.length; i++) if (Math.abs(c.eq[i].g) > 0.005) this.eq[i].process(L, R, L, R, n);
    for (const s of this.smooth) s.process(L, R, n, c.smooth);

    const [aL, aR, bL, bR, hL, hR] = this.t;
    this.lp1[0].process(L, R, aL, aR, n); this.lp1[1].process(aL, aR, aL, aR, n); this.ap.process(aL, aR, aL, aR, n);
    this.hp1[0].process(L, R, hL, hR, n); this.hp1[1].process(hL, hR, hL, hR, n);
    this.lp2[0].process(hL, hR, bL, bR, n); this.lp2[1].process(bL, bR, bL, bR, n);
    this.hp2[0].process(hL, hR, hL, hR, n); this.hp2[1].process(hL, hR, hL, hR, n);
    this.glue[0].process(aL, aR, n, c.glue[0].thr, c.glue[0].slope, c.glue[0].makeup);
    this.glue[1].process(bL, bR, n, c.glue[1].thr, c.glue[1].slope, c.glue[1].makeup);
    this.glue[2].process(hL, hR, n, c.glue[2].thr, c.glue[2].slope, c.glue[2].makeup);

    const S = aL, Z = aR, w = c.width; // reuse scratch for the side signal
    for (let i = 0; i < n; i++) { const l = aL[i] + bL[i] + hL[i], r = aR[i] + bR[i] + hR[i]; L[i] = (l + r) / 2; S[i] = (l - r) / 2; Z[i] = 0; }
    this.side.process(S, Z, S, Z, n);
    for (let i = 0; i < n; i++) { const m = L[i], s = S[i] * w; L[i] = m + s; R[i] = m - s; }
  }
  _post(L, R, n, c) {
    const d = c.warmth * 1.6, bias = c.warmth * 0.18, tb = Math.tanh(bias), wn = d > 1e-3 ? 1 / (d * (1 - tb * tb)) : 0;
    const g1 = db2lin(c.gain), g0 = this.postGain ?? g1; this.postGain = g1; const dg = (g1 - g0) / n;
    const top = db2lin(c.ceiling + c.clip), knee = top * 0.7, room = top - knee, on = c.clip < 11.9;
    const shape = (x, i) => {
      if (wn) x = (Math.tanh(d * x + bias) - tb) * wn;
      x *= g0 + dg * i;
      if (on) { if (x > knee) x = knee + room * Math.tanh((x - knee) / room); else if (x < -knee) x = -knee + room * Math.tanh((x + knee) / room); }
      return x;
    };
    this.os[0].process(L, n, shape); this.os[1].process(R, n, shape);
    const s = this.dc, r = 1 - 2 * Math.PI * 4 / this.fs; // removes the offset asymmetric warmth creates
    for (let i = 0; i < n; i++) {
      const x = L[i], y = R[i]; s[1] = x - s[0] + r * s[1]; s[0] = x; s[3] = y - s[2] + r * s[3]; s[2] = y; L[i] = s[1]; R[i] = s[3];
    }
    this.limiter.process(L, R, n, db2lin(c.ceiling - 0.05));
  }
  get reductionDb() { return 20 * Math.log10(this.limiter.reduction); }
}

function structuredCloneLite(c) { return { ...c, eq: c.eq.map((e) => ({ ...e })), glue: c.glue.map((g) => ({ ...g })) }; }
