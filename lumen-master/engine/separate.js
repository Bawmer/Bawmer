// HT-Demucs inference on onnxruntime: chunked overlap-add, optional shift averaging, exact-sum residual.
import { createRequire } from 'node:module';
const require = createRequire(import.meta.url);

export const MODEL_RATE = 44100;
export const SEGMENT = 343980;
const OVERLAP = 0.25;

const window = (() => {
  const w = new Float32Array(SEGMENT), f = Math.floor(SEGMENT * OVERLAP);
  for (let i = 0; i < SEGMENT; i++) w[i] = Math.min(1, (i + 1) / f, (SEGMENT - i) / f);
  return w;
})();

export class Cancelled extends Error { constructor() { super('Cancelled'); this.name = 'Cancelled'; } }

async function openCpu(file, threads) {
  const ort = require('onnxruntime-node');
  return ort.InferenceSession.create(file, {
    // Memory patterns make the second run ask for one block of over 2 GB, which Electron's allocator aborts on.
    executionProviders: ['cpu'], graphOptimizationLevel: 'extended', enableMemPattern: false, executionMode: 'sequential', intraOpNumThreads: threads, logSeverityLevel: 3,
  });
}

/** Runs one segment (planar stereo) into `into`, which is reused between segments. */
async function infer(session, input, sources, into = new Float32Array(sources * 2 * SEGMENT)) {
  if (session.infer) return session.infer(input, into); // NVIDIA helper
  const { Tensor } = require('onnxruntime-node');
  await session.run({ [session.inputNames[0]]: new Tensor('float32', input, [1, 2, SEGMENT]) }, { [session.outputNames[0]]: new Tensor('float32', into, [1, sources, 2, SEGMENT]) });
  return into;
}

/** Start of the loudest segment: comparing near-silence would reject a perfectly good card. */
function loudest(L, R) {
  const step = SEGMENT >> 2, e = []; for (let s = 0; s < L.length; s += step) { let v = 0; for (let i = s; i < Math.min(L.length, s + step); i += 8) v += L[i] * L[i] + R[i] * R[i]; e.push(v); }
  let best = 0, top = -1; for (let i = 0; i < e.length; i++) { const v = e[i] + (e[i + 1] || 0) + (e[i + 2] || 0) + (e[i + 3] || 0); if (v > top) { top = v; best = i; } } return best * step;
}

/** Relative error between two outputs; used to decide whether a GPU can be trusted. */
export function mismatch(a, b) {
  let e = 0, p = 0; for (let i = 0; i < a.length; i++) { const d = a[i] - b[i]; e += d * d; p += b[i] * b[i]; }
  return Number.isFinite(e) ? Math.sqrt(e / Math.max(p, 1e-12)) : Infinity;
}

/**
 * @param model { sources: [...], parts: [{ file, take: [source names] }] }
 *   A plain model has one part delivering every source; the fine-tuned set has one specialist per source.
 *   gpu: null, or { open(file, sources), trust: { has(file), add(file) } }
 */
export async function separate(L, R, model, { shifts = 1, gpu = null, threads = 0, exact = true, signal, onProgress = () => {}, onDevice = () => {}, open = openCpu } = {}) {
  const n = L.length, S = model.sources.length, stride = Math.floor(SEGMENT * (1 - OVERLAP));
  let mean = 0, sq = 0; for (let i = 0; i < n; i++) mean += (L[i] + R[i]) / 2; mean /= Math.max(1, n);
  for (let i = 0; i < n; i++) sq += ((L[i] + R[i]) / 2 - mean) ** 2;
  const std = Math.sqrt(sq / Math.max(1, n)), out = model.sources.map(() => [new Float32Array(n), new Float32Array(n)]);
  if (std < 1e-7) { onDevice('cpu'); return { stems: out, device: 'cpu', reason: null }; }

  // Shift averaging: each pass sees the music at a different offset; the average has fewer artefacts.
  const passes = []; for (let s = 0; s < shifts; s++) {
    const lead = Math.round(s * 22050 / shifts), starts = [];
    for (let a = -lead; ; a += stride) { starts.push(a); if (a + SEGMENT >= n) break; } passes.push(starts);
  }
  const total = passes.reduce((a, p) => a + p.length, 0) * model.parts.length; let done = 0, device = gpu ? 'gpu' : 'cpu', reason = null, detail;
  const weight = new Float32Array(n); for (const p of passes) for (const a of p) for (let i = Math.max(0, -a); i < SEGMENT && a + i < n; i++) weight[a + i] += window[i];
  const input = new Float32Array(SEGMENT * 2), buffer = new Float32Array(S * 2 * SEGMENT);
  const fill = (a) => { for (let i = 0; i < SEGMENT; i++) { const p = a + i, ok = p >= 0 && p < n; input[i] = ok ? (L[p] - mean) / std : 0; input[SEGMENT + i] = ok ? (R[p] - mean) / std : 0; } };

  for (const part of model.parts) {
    const check = () => { if (signal?.aborted) throw new Cancelled(); }; check();
    let session = null;
    if (device === 'gpu') {
      try {
        session = await gpu.open(part.file, S);
        if (!gpu.trust.has(part.file)) {
          // First time with this card, driver and model: the result must match the processor's.
          fill(loudest(L, R)); const g = await infer(session, input, S), c = await open(part.file, threads), err = mismatch(g, await infer(c, input, S)); await c.release?.();
          if (!(err < 0.02)) throw new Error('The card computed different stems than the processor.'); gpu.trust.add(part.file);
        }
      } catch (e) { await session?.release?.(); session = null; check(); device = 'cpu'; reason = e.message; detail = e.detail; }
    }
    session ??= await open(part.file, threads); onDevice(device); check();
    try {
      for (const starts of passes) for (const a of starts) {
        check(); fill(a);
        let y;
        try { y = await infer(session, input, S, buffer); }
        catch (e) {
          if (device !== 'gpu') throw e; // for example out of video memory: finish on the processor
          await session.release?.(); check(); device = 'cpu'; reason = e.message; detail = e.detail; onDevice(device); session = await open(part.file, threads); y = await infer(session, input, S, buffer);
        }
        for (const name of part.take) {
          const s = model.sources.indexOf(name), o = s * 2 * SEGMENT, [oL, oR] = out[s];
          for (let i = Math.max(0, -a); i < SEGMENT && a + i < n; i++) { oL[a + i] += y[o + i] * window[i]; oR[a + i] += y[o + SEGMENT + i] * window[i]; }
        }
        onProgress(++done / total);
      }
    } finally { await session.release?.(); }
  }
  for (const [oL, oR] of out) for (let i = 0; i < n; i++) { const k = std / weight[i]; oL[i] = oL[i] * k; oR[i] = oR[i] * k; }
  if (exact) {
    // Whatever the network dropped goes to "other", so all stems together null against the original.
    const [xL, xR] = out[model.sources.indexOf('other')];
    for (let i = 0; i < n; i++) { let l = L[i], r = R[i]; for (let s = 0; s < S; s++) { l -= out[s][0][i]; r -= out[s][1][i]; } xL[i] += l; xR[i] += r; }
  }
  return { stems: out, device, reason, detail };
}
