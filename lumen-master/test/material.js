// Synthetic song (kick, bass, hats, snare, chords) with a real mix's crest factor and stereo image.
export function song(seconds, fs, parts = null) {
  const n = Math.round(seconds * fs), L = new Float32Array(n), R = new Float32Array(n), beat = 60 / 124; let seed = 7, nl = 0, nr = 0;
  const rnd = () => { seed = (seed * 1664525 + 1013904223) >>> 0; return seed / 2147483648 - 1; };
  const has = (p) => !parts || parts.includes(p), roots = [55, 43.65, 65.41, 49];
  for (let i = 0; i < n; i++) {
    const t = i / fs, b = t / beat, kt = (b % 1) * beat, ht = ((b + 0.5) % 1) * beat, st = ((b + 1) % 2) * beat, bar = Math.floor(b / 4), f = roots[bar % 4];
    const w1 = rnd(), w2 = rnd(); nl = w1 - nl * 0.6; nr = w2 - nr * 0.6; let c = 0, l = 0, r = 0;
    if (has('drums')) {
      c += 0.55 * Math.sin(2 * Math.PI * (48 * kt + 5.5 * (1 - Math.exp(-kt * 30)))) * Math.exp(-kt * 9);
      l += nl * 0.05 * Math.exp(-ht * 40); r += nr * 0.05 * Math.exp(-ht * 40);
      c += 0.16 * (w1 + Math.sin(2 * Math.PI * 190 * st)) * Math.exp(-st * 18);
    }
    if (has('bass')) c += 0.16 * Math.tanh(2 * Math.sin(2 * Math.PI * f * t)) * Math.min(1, kt * 12);
    if (has('chords')) for (const [k, m] of [4, 4.76, 5.99, 8].entries()) for (let h = 1; h < 7; h++) {
      const s = 0.03 / h; l += s * Math.sin(2 * Math.PI * f * m * h * 1.002 * t + k); r += s * Math.sin(2 * Math.PI * f * m * h * 0.998 * t + k * 2);
    }
    L[i] = (c + l) * 0.6; R[i] = (c + r) * 0.6;
  }
  return [L, R];
}
