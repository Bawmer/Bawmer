// The card test behind the "Test the card" button: same music on the processor and on the card, compared and timed.
import { separate, mismatch, SEGMENT, MODEL_RATE } from './separate.js';

/** Six seconds of drums, bass and chords, so nobody has to pick a file. */
function music() {
  const n = MODEL_RATE * 6, L = new Float32Array(n), R = new Float32Array(n), beat = MODEL_RATE / 2; let seed = 1; const noise = () => { seed = (seed * 16807) % 2147483647; return seed / 1073741823.5 - 1; };
  for (let i = 0; i < n; i++) {
    const t = i / MODEL_RATE, p = (i % beat) / MODEL_RATE, h = ((i + beat / 2) % beat) / MODEL_RATE, kick = Math.sin(2 * Math.PI * (50 * p - 6 * Math.exp(-p * 30))) * Math.exp(-p * 9) * 0.5, hat = noise() * Math.exp(-h * 60) * 0.15, bass = Math.sin(2 * Math.PI * 55 * t) * 0.2;
    L[i] = kick + hat + bass + (Math.sin(2 * Math.PI * 220 * t) + Math.sin(2 * Math.PI * 277.2 * t)) * 0.07; R[i] = kick + hat + bass + (Math.sin(2 * Math.PI * 220 * t) + Math.sin(2 * Math.PI * 329.6 * t)) * 0.07;
  }
  return [L, R];
}

/** open(file, sources) starts the card. Throws only on cancel or if the processor itself fails. */
export async function testCard(model, open, { threads, signal, onProgress = () => {}, openProcessor } = {}) {
  const [L, R] = music(), S = model.sources.length, file = model.parts[0].file, clock = () => performance.now() / 1000;
  let t = clock(); const cpu = await separate(L, R, model, { threads, signal, open: openProcessor, exact: false }), processor = clock() - t; onProgress(0.5);
  t = clock(); const card = await separate(L, R, model, { threads, signal, open: openProcessor, exact: false, gpu: { open, trust: { has: () => true, add() {} } } }), first = clock() - t; onProgress(0.8);
  if (card.device !== 'gpu') return { ok: false, reason: card.reason, detail: card.detail, processor };
  const flat = (r) => Float32Array.from({ length: S * L.length }, (_, i) => r.stems[Math.floor(i / L.length)][0][i % L.length]), difference = mismatch(flat(card), flat(cpu));
  // Speed without start-up: the second and third segment in a running session.
  const session = await open(file, S); try { const x = new Float32Array(2 * SEGMENT).map((_, i) => L[i % L.length]), y = new Float32Array(S * 2 * SEGMENT); await session.infer(x, y); t = clock(); await session.infer(x, y); await session.infer(x, y); } finally { await session.release(); }
  const segment = (clock() - t) / 2, ok = difference < 0.02; onProgress(1);
  return { ok, reason: ok ? null : 'The card computed different stems than the processor.', processor, first, segment, difference, speed: SEGMENT / MODEL_RATE / segment };
}
