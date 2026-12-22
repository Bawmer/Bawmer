// node test/nvidia.check.mjs <model folder> <pack folder>
// Installs the real NVIDIA pack and exercises the helper. On a PC with a card it also measures CUDA.
import assert from 'node:assert/strict';
import path from 'node:path';
import { openCuda, ensurePack, nvidiaStatus } from '../engine/nvidia.js';
import { separate, SEGMENT, mismatch } from '../engine/separate.js';
import { ensureModel } from '../engine/models.js';
import { song } from './material.js';

const [models, packs] = process.argv.slice(2).map((p) => path.resolve(p)), model = await ensureModel(models, 'fast'), file = model.parts[0].file; let t = Date.now();
const lap = (s) => { console.log(`ok - ${s} (${((Date.now() - t) / 1000).toFixed(1)} s)`); t = Date.now(); };
await ensurePack(packs); lap('pack installed');
const card = await nvidiaStatus(packs), [L, R] = song(6, 44100), trust = { has: () => true, add() {} }, cpu = await separate(L, R, model, {}); lap('processor');
const run = (mode) => separate(L, R, model, { gpu: { trust, open: (f, n) => openCuda(packs, f, n, { mode, index: card?.index }) } });
const viaHelper = await run('cpu'); assert.equal(viaHelper.device, 'gpu', viaHelper.reason); const e = mismatch(viaHelper.stems[0][0], cpu.stems[0][0]); assert.ok(e < 1e-3, String(e)); lap(`helper on the processor, difference ${e.toExponential(1)}`);
console.log('card:', card);
if (card && !card.problem) {
  const s = await openCuda(packs, file, 4, { index: card.index }), x = new Float32Array(SEGMENT * 2).map(() => Math.random() - 0.5), y = new Float32Array(SEGMENT * 8); lap('CUDA session'); await s.infer(x, y); lap('first segment'); await s.infer(x, y); lap('second segment'); await s.release();
  const g = await run('cuda'); assert.equal(g.device, 'gpu', g.reason); const d = mismatch(g.stems[0][0], cpu.stems[0][0]); assert.ok(d < 0.02, String(d)); lap(`CUDA stems, difference ${d.toExponential(1)}`);
} else {
  const err = await openCuda(packs, file, 4, { mode: 'cuda' }).then(() => null, (x) => x); assert.ok(err, 'must fail without a card'); console.log('without a card:', err.detail);
  // 126/127 would mean a DLL of the pack is missing. A CUDA error means everything loaded and only the card is absent.
  assert.doesNotMatch(err.detail, /Failed to load library|error 12[67]\b/); assert.match(err.detail, /CUDA failure (100|801)\b/); lap('all NVIDIA libraries load; only the card is missing');
}
