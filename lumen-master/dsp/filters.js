// Biquad designs (RBJ cookbook) and a stereo transposed direct form II section.
export const db2lin = (db) => Math.pow(10, db / 20);
export const lin2db = (x) => 20 * Math.log10(Math.max(x, 1e-12));

export function design(type, fs, f, gainDb = 0, q = Math.SQRT1_2) {
  const w = 2 * Math.PI * Math.min(f, fs * 0.49) / fs;
  const cw = Math.cos(w), sw = Math.sin(w), alpha = sw / (2 * q);
  const A = Math.pow(10, gainDb / 40), sa = 2 * Math.sqrt(A) * alpha;
  let b0, b1, b2, a0, a1, a2;
  switch (type) {
    case 'lowpass': b1 = 1 - cw; b0 = b2 = b1 / 2; a0 = 1 + alpha; a1 = -2 * cw; a2 = 1 - alpha; break;
    case 'highpass': b1 = -(1 + cw); b0 = b2 = -b1 / 2; a0 = 1 + alpha; a1 = -2 * cw; a2 = 1 - alpha; break;
    case 'bandpass': b0 = alpha; b1 = 0; b2 = -alpha; a0 = 1 + alpha; a1 = -2 * cw; a2 = 1 - alpha; break;
    case 'allpass': b0 = 1 - alpha; b1 = -2 * cw; b2 = 1 + alpha; a0 = 1 + alpha; a1 = -2 * cw; a2 = 1 - alpha; break;
    case 'peak': b0 = 1 + alpha * A; b1 = -2 * cw; b2 = 1 - alpha * A; a0 = 1 + alpha / A; a1 = -2 * cw; a2 = 1 - alpha / A; break;
    case 'lowshelf':
      b0 = A * ((A + 1) - (A - 1) * cw + sa); b1 = 2 * A * ((A - 1) - (A + 1) * cw); b2 = A * ((A + 1) - (A - 1) * cw - sa);
      a0 = (A + 1) + (A - 1) * cw + sa; a1 = -2 * ((A - 1) + (A + 1) * cw); a2 = (A + 1) + (A - 1) * cw - sa; break;
    case 'highshelf':
      b0 = A * ((A + 1) + (A - 1) * cw + sa); b1 = -2 * A * ((A - 1) + (A + 1) * cw); b2 = A * ((A + 1) + (A - 1) * cw - sa);
      a0 = (A + 1) - (A - 1) * cw + sa; a1 = 2 * ((A - 1) - (A + 1) * cw); a2 = (A + 1) - (A - 1) * cw - sa; break;
    default: throw new Error('unknown filter ' + type);
  }
  return [b0 / a0, b1 / a0, b2 / a0, a1 / a0, a2 / a0];
}

/** Magnitude response in dB at frequency f. */
export function responseDb([b0, b1, b2, a1, a2], fs, f) {
  const w = 2 * Math.PI * f / fs, c1 = Math.cos(w), s1 = Math.sin(w), c2 = Math.cos(2 * w), s2 = Math.sin(2 * w);
  const nr = b0 + b1 * c1 + b2 * c2, ni = b1 * s1 + b2 * s2, dr = 1 + a1 * c1 + a2 * c2, di = a1 * s1 + a2 * s2;
  return 10 * Math.log10((nr * nr + ni * ni) / (dr * dr + di * di));
}

export class Biquad {
  constructor(coefs = [1, 0, 0, 0, 0]) { this.set(coefs); this.l1 = this.l2 = this.r1 = this.r2 = 0; }
  set(c) { [this.b0, this.b1, this.b2, this.a1, this.a2] = c; }
  /** Filters stereo; output may alias input. */
  process(iL, iR, oL, oR, n) {
    const { b0, b1, b2, a1, a2 } = this;
    let { l1, l2, r1, r2 } = this;
    for (let i = 0; i < n; i++) {
      const x = iL[i], y = b0 * x + l1;
      l1 = b1 * x - a1 * y + l2; l2 = b2 * x - a2 * y; oL[i] = y;
      const u = iR[i], v = b0 * u + r1;
      r1 = b1 * u - a1 * v + r2; r2 = b2 * u - a2 * v; oR[i] = v;
    }
    // Flush denormals so long silences stay cheap.
    if (Math.abs(l1) + Math.abs(l2) + Math.abs(r1) + Math.abs(r2) < 1e-25) l1 = l2 = r1 = r2 = 0;
    this.l1 = l1; this.l2 = l2; this.r1 = r1; this.r2 = r2;
  }
}
