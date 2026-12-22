// NVIDIA support: card detection, the one-time NVIDIA pack, and sessions that run in the native helper.
import fs from 'node:fs';
import path from 'node:path';
import { execFile, spawn } from 'node:child_process';
import { fetchFile, unzip } from './download.js';
import { Cancelled, SEGMENT } from './separate.js';

const PY = 'https://files.pythonhosted.org/packages/';
/** CUDA 13 libraries from NVIDIA's own packages, and Microsoft's CUDA build of ONNX Runtime. */
export const PACK = {
  id: 'cuda13-ort1.31.1',
  parts: [
    { file: 'onnxruntime.zip', url: 'https://api.nuget.org/v3-flatcontainer/microsoft.ml.onnxruntime.gpu.windows/1.31.1/microsoft.ml.onnxruntime.gpu.windows.1.31.1.nupkg', size: 160446793, sha256: '9c9c7c951b9e76036b5e90d2a519359969d717d1c16dfc718c808afb42d778b1' },
    { file: 'cudart.zip', url: PY + '37/8c/a1a67a5279c74ee8c81645b7525f20fe9a7470015d5af6c6a0146a9b6977/nvidia_cuda_runtime-13.5.76-py3-none-win_amd64.whl', size: 2799982, sha256: '424d690b162ede9cfca058fb9f48a195d34cd67a424040a75fceb467b5caf9c8' },
    { file: 'cublas.zip', url: PY + 'a9/c8/1cffcc871945b15f841dc38b0667cc9c47581e355765f6a334e5718bdf5f/nvidia_cublas-13.11.0.59-py3-none-win_amd64.whl', size: 382714188, sha256: 'd588500dea1bbb55139862456cfb9d869c984ffd408a28f04351a47f19eec3b0' },
    { file: 'cufft.zip', url: PY + '29/cc/bcf51cdb1086e551c63af58ec0cd2d2bdf97c1e7319f7f751ef7cd028375/nvidia_cufft-12.5.0.65-py3-none-win_amd64.whl', size: 165610015, sha256: '4c14de5c90208d5d50c1e2edaa2be6777d9bc7938974a55add94606c0ce20ef7' },
    { file: 'cudnn.zip', url: PY + '72/1f/be49a32a69014d8fb1d11542928deb9bb23c187c8164a3b4d091d33986a4/nvidia_cudnn_cu13-9.29.0.40-py3-none-win_amd64.whl', size: 408467699, sha256: '62d58751d449331dd064c94935a8c89b39c8812b27c10b793e1c457f7a87b0c5' },
    // Loaded by name at run time by cuBLAS, cuDNN and cuFFT when they compile a kernel for the card.
    { file: 'nvrtc.zip', url: PY + '9c/ee/fe8d7ad2c5b1622f468679ac61f2d45e046c93e9c53db5a22e8049ce1a02/nvidia_cuda_nvrtc-13.5.79-py3-none-win_amd64.whl', size: 50215425, sha256: '2c0103d6359b7e4cc772545e61cc0e0c7eb2cc5c20065bd6439293f20eea969f' },
    { file: 'nvjitlink.zip', url: PY + '8c/e0/386cbba6ed9cf24475c44c4e85275c5e3c07fdc7a398c5dc6468cacadb39/nvidia_nvjitlink-13.5.79-py3-none-win_amd64.whl', size: 42267627, sha256: '999db16f69b485ca0ce1c81fbdd28a308137662d8f6585790ab75b49510c83b8' },
  ],
};
const MIN_DRIVER = 580, MIN_COMPUTE = 7.5; // CUDA 13; Turing (GTX 16, RTX 20) and newer
const wanted = (n) => /\.dll$/i.test(n) && !/tensorrt|cufftw|nvblas/i.test(n) && (!/onnxruntime/i.test(n) || n.startsWith('runtimes/win-x64/native/'));

export const packDir = (root) => process.env.LUMEN_PACK || path.join(root, PACK.id);
/** Parts still to fetch. An older pack that lacks a part is topped up, not downloaded again. */
const missing = (root, pack = PACK) => process.env.LUMEN_PACK ? [] : pack.parts.filter((p) => !fs.existsSync(path.join(root, pack.id, p.file + '.done')));

const output = (cmd, args) => new Promise((ok) => execFile(cmd, args, { windowsHide: true, timeout: 15000 }, (e, out) => ok(e ? null : out)));
/** Reads `nvidia-smi` lines (name, driver, memory in MiB, compute capability) and picks the best usable card. */
export function parseSmi(text) {
  const cards = (text || '').trim().split(/\r?\n/).map((l) => l.split(',').map((x) => x.trim())).filter((c) => c.length >= 4).map(([name, driver, mb, cc], index) => {
    const c = { index, name, driver, memory: parseFloat(mb) || 0, compute: parseFloat(cc) || 0, problem: null };
    if (c.compute && c.compute < MIN_COMPUTE) c.problem = `${name} is too old for the AI libraries. A GTX 16 or RTX card is needed, so the processor is used.`;
    else if (parseFloat(driver) < MIN_DRIVER) c.problem = `${name} found, but its driver ${driver} is too old. Install NVIDIA driver ${MIN_DRIVER} or newer to use it.`;
    return c;
  });
  return cards.sort((a, b) => !!a.problem - !!b.problem || b.compute - a.compute || b.memory - a.memory)[0] || null;
}
let card; // undefined = not looked yet
export async function nvidiaStatus(root) {
  if (!card) {
    const q = ['--query-gpu=name,driver_version,memory.total,compute_cap', '--format=csv,noheader,nounits'], sys = path.join(process.env.SystemRoot || 'C:\\Windows', 'System32', 'nvidia-smi.exe');
    card = process.env.LUMEN_SMI ? parseSmi(process.env.LUMEN_SMI) : process.platform === 'win32' ? parseSmi(await output(fs.existsSync(sys) ? sys : 'nvidia-smi', q)) : null;
  }
  const left = missing(root); return card && { ...card, installed: !left.length, bytes: left.reduce((a, p) => a + p.size, 0) };
}

/** Downloads and unpacks what is missing. Needs about 1.2 GB of download and 1.8 GB on disk. */
export async function ensurePack(root, { fetchFn = fetch, signal, onProgress = () => {}, pack = PACK } = {}) {
  const parts = missing(root, pack); if (!parts.length) return; const dir = path.join(root, pack.id), total = parts.reduce((a, p) => a + p.size, 0); fs.mkdirSync(dir, { recursive: true }); let got = 0;
  for (const p of parts) {
    const stamp = path.join(dir, p.file + '.done'), zip = path.join(dir, p.file); let own = 0;
    if (!fs.existsSync(zip)) await fetchFile(dir, p, fetchFn, signal, (n) => { own += n; onProgress((got + own) / total); });
    if (signal?.aborted) throw new Cancelled();
    try { await unzip(zip, dir, wanted); } catch (e) { fs.rmSync(zip, { force: true }); throw e.code === 'ENOSPC' ? new Error('Not enough disk space for the NVIDIA pack.') : e; }
    fs.writeFileSync(stamp, ''); fs.rmSync(zip, { force: true });
    got += p.size; onProgress(got / total);
  }
}

const HELPER = path.join(import.meta.dirname, '..', 'native', 'bin', process.platform === 'win32' ? 'lumen-gpu.exe' : 'lumen-gpu').replace(/app\.asar(?!\.unpacked)/, 'app.asar.unpacked');

/** Turns ONNX Runtime's messages into something a musician can act on. The original goes to engine.log. */
export function explain(text) {
  console.error('NVIDIA:', text);
  if (/out of memory|OUT_OF_MEMORY|failed to allocate|bad allocation/i.test(text)) return 'Not enough free video memory. Close games, browsers or other GPU programs and split again.';
  if (/did not answer/.test(text)) return 'The graphics card did not answer. Restart the PC and update the NVIDIA driver if this happens again.';
  if (/error 126|error 127|onnxruntime\.dll could not|Failed to load library/i.test(text)) return 'The NVIDIA libraries could not be loaded. Update the NVIDIA driver and try again.';
  if (/no CUDA-capable|CUDA failure (100|801)\b|driver version is insufficient|CUDA failure 35\b/i.test(text)) return 'The driver offers no CUDA. Update the NVIDIA driver and try again.';
  return 'The graphics card reported an error. Update the NVIDIA driver if this happens again.';
}
class GpuError extends Error { constructor(text) { super(text === 'Cancelled' ? text : explain(text)); this.detail = text; } }

/** Starts the helper with one model. Resolves once the model sits on the card. */
export async function openCuda(root, file, sources, { index = 0, mode = process.env.LUMEN_GPU_MODE || 'cuda', signal, timeout = 180000, helper = [HELPER] } = {}) {
  // The device order below is the one nvidia-smi uses.
  const dir = packDir(root), p = spawn(helper[0], [...helper.slice(1), dir, file, String(sources), String(SEGMENT), mode], { windowsHide: true, stdio: ['pipe', 'pipe', 'pipe'], env: { ...process.env, CUDA_DEVICE_ORDER: 'PCI_BUS_ID', CUDA_VISIBLE_DEVICES: String(index), PATH: dir + path.delimiter + (process.env.PATH || process.env.Path || '') } });
  let err = '', dead = null, wake = null, chunks = [], have = 0; const notify = () => { wake?.(); wake = null; };
  p.stderr.on('data', (d) => { err = (err + d).slice(-4000); }); p.stdin.on('error', () => {});
  p.stdout.on('data', (d) => { chunks.push(d); have += d.length; notify(); });
  p.on('error', (e) => { dead = e.message; notify(); }); p.on('close', (c, s) => { dead ??= `The GPU helper stopped (${c ?? s}). ${err.trim().split('\n').pop()}`; notify(); });
  // A hung driver must not hang the app, and Cancel must work while the card is busy.
  const stop = (why) => { dead ??= why; p.kill(); notify(); }, abort = () => stop('Cancelled'); signal?.addEventListener('abort', abort); if (signal?.aborted) abort();
  const limited = async (work) => { const t = setTimeout(stop, timeout, 'The card did not answer.'); try { return await work(); } finally { clearTimeout(t); } };
  const take = async (n, into = Buffer.allocUnsafe(n)) => {
    let o = 0;
    while (o < n) {
      if (!chunks.length) { if (dead) throw new GpuError(dead); await new Promise((r) => { wake = r; }); continue; }
      const c = chunks[0], k = Math.min(c.length, n - o); c.copy(into, o, 0, k); o += k; have -= k; if (k === c.length) chunks.shift(); else chunks[0] = c.subarray(k);
    } return into;
  };
  const status = async () => { if ((await take(1))[0]) throw new GpuError((await take((await take(4)).readUInt32LE())).toString()); };
  try { await limited(status); } catch (e) { signal?.removeEventListener('abort', abort); p.kill(); throw e; }
  return {
    infer: (input, into) => limited(async () => { if (dead) throw new GpuError(dead); p.stdin.write(Buffer.from(input.buffer, input.byteOffset, input.byteLength)); await status(); await take(into.byteLength, Buffer.from(into.buffer, into.byteOffset, into.byteLength)); return into; }),
    async release() { signal?.removeEventListener('abort', abort); p.stdin.end(); if (!dead) await Promise.race([new Promise((r) => p.once('close', r)), new Promise((r) => setTimeout(r, 4000))]); p.kill(); },
  };
}

/** Remembers which card, driver and model already matched the processor, so the check runs only once. */
export function trust(root, gpu) {
  const f = path.join(packDir(root), 'verified.json'), key = (file) => [gpu.name, gpu.driver, path.basename(file)].join('|'); let all = {}; try { all = JSON.parse(fs.readFileSync(f)); } catch { /* first time */ }
  return { has: (file) => all[key(file)] === true, add: (file) => { all[key(file)] = true; try { fs.writeFileSync(f, JSON.stringify(all)); } catch { /* checked again next time */ } } };
}
