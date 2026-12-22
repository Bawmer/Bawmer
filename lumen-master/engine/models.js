// Stem models: MIT-licensed HT-Demucs v4 weights (Meta), ONNX export by StemSplitio, pinned by commit and SHA-256.
import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import { Cancelled } from './separate.js';

const HF = 'https://huggingface.co/StemSplitio/', FT = HF + 'htdemucs-ft-onnx/resolve/8616370ed541bc183dbe15fb0d54d5f49918f47e/';
const four = ['drums', 'bass', 'other', 'vocals'];
const ft = (stem, sha256) => ({ file: `htdemucs_ft_${stem}_fp16weights.onnx`, url: FT + `htdemucs_ft_${stem}_fp16weights.onnx`, size: 165612636, sha256, take: [stem] });

export const MODELS = {
  fast: { name: 'Fast', sources: four, parts: [{ file: 'htdemucs_fp16weights.onnx', url: HF + 'htdemucs-onnx/resolve/d54ed9eb60e258ea82131c6ee14578628816456a/htdemucs_fp16weights.onnx', size: 165612636, sha256: 'd05c269d0178d2a72ad484b10b11dd370193fc923201c3b27a99f848745db70a', take: four }] },
  best: { name: 'Studio', sources: four, parts: [
    ft('drums', '047764dff888cfb87da917013377d4ec7a134f7419cbe486d9c339aa17975ddd'), ft('bass', 'b533037176b14b2df31c92a5d5b3d5660d0811b9b360d3db761964768b079961'),
    ft('other', 'b739171a7057b3107bb0711c6222d4a619b41b13a8f04026431d30f32ad2bd71'), ft('vocals', '0cbe651f535415c9d26a7bb614f7d322dd5a080fa0298f2e50f478030a994dce')] },
  six: { name: 'Six stems', sources: [...four, 'guitar', 'piano'], parts: [{ file: 'htdemucs_6s_fp16weights.onnx', url: HF + 'htdemucs-6s-onnx/resolve/49df9b6989cf2150840ea65b0bef77a2e471b678/htdemucs_6s_fp16weights.onnx', size: 136428532, sha256: '7ce55792e2231c93fbf92de95f5fd5b3a5e6c89f7db690dfd693e8f1dce56869', take: [...four, 'guitar', 'piano'] }] },
};

const present = (dir, p) => { try { return fs.statSync(path.join(dir, p.file)).size === p.size; } catch { return false; } };
export function modelStatus(dir) {
  return Object.fromEntries(Object.entries(MODELS).map(([id, m]) => [id, { bytes: m.parts.reduce((a, p) => a + p.size, 0), missing: m.parts.filter((p) => !present(dir, p)).reduce((a, p) => a + p.size, 0), sources: m.sources }]));
}

async function fetchFile(dir, part, fetchFn, signal, onBytes) {
  const part_ = path.join(dir, part.file + '.part'), hash = crypto.createHash('sha256'); let have = 0;
  if (fs.existsSync(part_)) { have = fs.statSync(part_).size; if (have >= part.size) { fs.rmSync(part_); have = 0; } }
  let res;
  try { res = await fetchFn(part.url, { signal, headers: have ? { Range: `bytes=${have}-` } : {} }); }
  catch (e) { if (signal?.aborted) throw new Cancelled(); throw new Error('The model could not be downloaded. Check the internet connection and try again.'); }
  if (!res.ok) throw new Error(`The model server answered ${res.status}. Try again later.`);
  if (res.status !== 206) have = 0;
  if (have) for await (const c of fs.createReadStream(part_)) hash.update(c);
  onBytes(have);
  const fd = fs.openSync(part_, have ? 'a' : 'w');
  try { for await (const c of res.body) { if (signal?.aborted) throw new Cancelled(); fs.writeSync(fd, c); hash.update(c); onBytes(c.length); } }
  catch (e) { if (signal?.aborted) throw new Cancelled(); if (e.code === 'ENOSPC') throw new Error('Not enough disk space for the model.'); throw new Error('The download was interrupted. Start again to continue where it stopped.'); }
  finally { fs.closeSync(fd); }
  if (hash.digest('hex') !== part.sha256) { fs.rmSync(part_, { force: true }); throw new Error('The downloaded model is damaged. Try again.'); }
  fs.renameSync(part_, path.join(dir, part.file));
}

/** Downloads what is missing and returns the model with absolute file paths. */
export async function ensureModel(dir, id, { fetchFn = fetch, signal, onProgress = () => {} } = {}) {
  const m = MODELS[id]; if (!m) throw new Error('Unknown model');
  fs.mkdirSync(dir, { recursive: true });
  const todo = m.parts.filter((p) => !present(dir, p)), total = todo.reduce((a, p) => a + p.size, 0); let got = 0;
  for (const p of todo) { const base = got; let own = 0; await fetchFile(dir, p, fetchFn, signal, (n) => { own += n; onProgress((base + own) / total); }); got = base + p.size; }
  return { sources: m.sources, parts: m.parts.map((p) => ({ file: path.join(dir, p.file), take: p.take })) };
}
