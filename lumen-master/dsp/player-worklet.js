// Real-time player: sums tracks, runs the mastering chain live, switches Original/Master sample-aligned.
import { MasterChain } from './chain.js';
import { LoudnessMeter } from './loudness.js';
import { TruePeak } from './fir.js';

class Player extends AudioWorkletProcessor {
  constructor() {
    super(); this.tracks = []; this.n = 0; this.pos = 0; this.playing = false; this.fade = 0; this.loop = null; this.seek = null;
    this.chain = null; this.master = false; this.mix = 0; this.trim = [1, 1]; this.g = [1, 1]; this.report = 0; this.gr = 0; this.peak = 0;
    this.l = new Float64Array(128); this.r = new Float64Array(128); this._meters();
    this.port.onmessage = (e) => this.on(e.data);
  }
  _meters() { this.meter = new LoudnessMeter(sampleRate); this.tp = [new TruePeak(), new TruePeak()]; this.peak = 0; }
  on(m) {
    switch (m.type) {
      case 'load': this.tracks = m.tracks.map((t) => ({ ...t, g: 0, gain: t.gain ?? 1, pan: t.pan ?? 0, gl: 0, gr: 0 })); this.n = m.tracks[0]?.L.length || 0; this.pos = Math.min(m.pos || 0, Math.max(0, this.n - 1)); this.loop = null; this.playing = m.playing || false; this.fade = 0; this.seek = null; this.chain = null; this.d = null; this._meters(); break;
      case 'mix': m.mix.forEach((x, i) => { if (this.tracks[i]) Object.assign(this.tracks[i], x); }); break;
      case 'config': if (!m.config) { this.chain = null; this.d = null; break; }
        if (this.chain) this.chain.setConfig(m.config); else { this.chain = new MasterChain(sampleRate, m.config); this.d = [new Float64Array(this.chain.latency), new Float64Array(this.chain.latency)]; this.dp = 0; } break;
      case 'monitor': this.master = m.master; this.trim = [m.originalGain, m.masterGain]; break;
      case 'play': this.playing = m.on; break;
      case 'seek': this.seek = Math.max(0, Math.min(this.n - 1, m.pos)); this._meters(); break;
      case 'loop': this.loop = m.loop; break;
      case 'resetPeak': this.peak = 0; break;
    }
  }
  process(_, [out]) {
    const L = out[0], R = out[1] || out[0], n = L.length, { l, r } = this, k = 1 / 480;
    const active = this.playing || this.fade > 0;
    if (active && this.n) {
      l.fill(0); r.fill(0); let p = this.pos; const lo = this.loop?.[0] ?? 0, hi = this.loop?.[1] ?? Infinity; let first = true, end = p;
      const go = this.playing && this.seek === null ? 1 : 0, f0 = this.fade;
      for (const t of this.tracks) {
        const tl = t.gain * Math.min(1, 1 - t.pan), tr = t.gain * Math.min(1, 1 + t.pan); let q = p, f = f0;
        for (let i = 0; i < n; i++) {
          t.gl += (tl - t.gl) * 0.004; t.gr += (tr - t.gr) * 0.004; f = go ? Math.min(1, f + k) : Math.max(0, f - k);
          if (q < this.n) { l[i] += t.L[q] * t.gl * f; r[i] += t.R[q] * t.gr * f; }
          q++; if (q === hi) q = lo;
        }
        if (first) { end = q; this.fadeNext = f; first = false; }
      }
      this.pos = end; this.fade = this.fadeNext;
      if (this.fade === 0 && this.seek !== null) { this.pos = this.seek; this.seek = null; }
      if (this.pos >= this.n + (this.chain?.latency || 0)) { this.playing = false; this.pos = 0; this.fade = 0; this.port.postMessage({ ended: true }); }
    } else { l.fill(0); r.fill(0); if (this.seek !== null) { this.pos = this.seek; this.seek = null; } }

    if (this.chain) {
      // Dry signal waits as long as the chain, so switching lands on the same sample.
      const [dl, dr] = this.d, a = this.dryL ||= new Float64Array(128), b = this.dryR ||= new Float64Array(128);
      for (let i = 0; i < n; i++) { a[i] = dl[this.dp]; b[i] = dr[this.dp]; dl[this.dp] = l[i]; dr[this.dp] = r[i]; if (++this.dp === dl.length) this.dp = 0; }
      this.chain.process(l, r, n); this.gr = Math.min(this.gr, this.chain.reductionDb);
      for (let i = 0; i < n; i++) {
        this.mix += ((this.master ? 1 : 0) - this.mix) * 0.008; this.g[0] += (this.trim[0] - this.g[0]) * 0.004; this.g[1] += (this.trim[1] - this.g[1]) * 0.004;
        const w = this.mix * this.g[1], d = (1 - this.mix) * this.g[0]; l[i] = l[i] * w + a[i] * d; r[i] = r[i] * w + b[i] * d;
      }
    }
    for (let i = 0; i < n; i++) { L[i] = l[i]; R[i] = r[i]; const a = this.tp[0].push(l[i]), b = this.tp[1].push(r[i]); if (a > this.peak) this.peak = a; if (b > this.peak) this.peak = b; }
    this.meter.process(l, r, n); if (this.meter.hops.length > 60) this.meter.hops.splice(0, 30);
    this.report += n;
    if (this.report >= sampleRate / 30) {
      this.report = 0;
      this.port.postMessage({ pos: this.pos, playing: this.playing, momentary: this.meter.recent(4), short: this.meter.recent(30), peak: this.peak, gr: this.gr }); this.gr = 0;
    }
    return true;
  }
}
registerProcessor('lumen-player', Player);
