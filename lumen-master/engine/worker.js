// Job server. Runs as a forked Node process, so a crash or a
// long render never touches the window. Two copies run: one for audio, one for the stem splitter.
import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import os from 'node:os';
import { decodeTo, readWav, writeWav, writeAudio, overview, freeName, prepareFolder } from './audio.js';
import { analyze } from '../dsp/analysis.js';
import { measure } from '../dsp/loudness.js';
import { solve, renderMaster } from '../dsp/master.js';
import { ensureModel, modelStatus, MODELS } from './models.js';
import { nvidiaStatus, openCuda, trust, ensurePack } from './nvidia.js';
import { testCard } from './gputest.js';
import { separate, MODEL_RATE, Cancelled } from './separate.js';

const [cacheDir, modelDir] = process.argv.slice(-2), gpuDir = path.join(modelDir, 'nvidia');
fs.mkdirSync(cacheDir, { recursive: true });
const send = (m) => process.send?.(m);
const jobs = new Map();
let last = null; // most recently read audio

function load(file) { if (last?.file !== file) last = { file, ...readWav(file) }; return last; }
function keyOf(file) { const s = fs.statSync(file); return crypto.createHash('sha1').update(`${path.resolve(file)}|${s.size}|${s.mtimeMs}`).digest('hex').slice(0, 20); }
const cores = () => Math.max(1, Math.ceil(os.availableParallelism() * 0.75)); // leave room for the DAW and playback
const clean = (name) => name.replace(/[<>:"/\\|?*\x00-\x1f]/g, '_').slice(0, 120);
const touch = (dir) => { const t = new Date(); try { fs.utimesSync(dir, t, t); } catch { /* cache age only */ } };

const methods = {
  async import({ file }) {
    const key = keyOf(file), dir = path.join(cacheDir, key), wav = path.join(dir, 'source.wav'), meta = path.join(dir, 'track.json');
    if (fs.existsSync(meta) && fs.existsSync(wav)) { touch(dir); return { ...JSON.parse(fs.readFileSync(meta)), wav }; } // the cache may have moved
    fs.mkdirSync(dir, { recursive: true });
    try {
      const info = await decodeTo(file, wav + '.tmp'), a = readWav(wav + '.tmp');
      if (!a.L.length) throw new Error('This file is empty.');
      fs.renameSync(wav + '.tmp', wav);
      const t = { key, file, wav, name: path.parse(file).name, info, analysis: analyze(a.L, a.R, a.fs), peaks: overview(a.L, a.R) };
      fs.writeFileSync(meta, JSON.stringify(t)); last = { file: wav, ...a }; return t;
    } catch (e) { fs.rmSync(dir, { recursive: true, force: true }); throw e; }
  },
  solve({ wav, analysis, settings, reference }) { const { L, R } = load(wav); return solve(L, R, fix(analysis), settings, reference); },
  async exportMaster({ track, settings, reference, dir, format, rate, name, loop }, { progress }) {
    prepareFolder(dir); let { wav, analysis } = track, a, tmp = null; analysis = fix(analysis);
    try {
      if (rate && rate !== analysis.fs) {
        // Converting first keeps the true-peak ceiling exact at the delivery rate.
        tmp = path.join(cacheDir, `src-${crypto.randomUUID()}.wav`); await decodeTo(track.file && fs.existsSync(track.file) && keyOf(track.file) === track.key ? track.file : wav, tmp, rate);
        a = readWav(tmp); analysis = analyze(a.L, a.R, a.fs);
      } else a = load(wav);
      const r = renderMaster(a.L, a.R, analysis, settings, reference, { loop, onProgress: progress });
      let file = await writeAudio(dir, name, r.L, r.R, analysis.fs, format), { lufs, truePeak } = r.measured;
      // MP3 encoding raises peaks. Measure what was really written and lower the level by the overshoot.
      for (let pass = 0; format === 'mp3' && pass < 3; pass++) {
        const check = path.join(cacheDir, `mp3-${crypto.randomUUID()}.wav`); let m;
        try { await decodeTo(file, check); const d = readWav(check); m = measure(d.L, d.R, d.fs); } finally { fs.rmSync(check, { force: true }); }
        ({ lufs, truePeak } = m); if (!(truePeak > settings.ceiling + 0.02)) break;
        const g = 10 ** ((settings.ceiling - truePeak - 0.03) / 20); for (const c of [r.L, r.R]) for (let i = 0; i < c.length; i++) c[i] *= g;
        fs.rmSync(file); file = await writeAudio(dir, name, r.L, r.R, analysis.fs, format);
      }
      return { file, lufs, truePeak };
    } finally { if (tmp) fs.rmSync(tmp, { force: true }); }
  },
  /** Result and a plain-text report the user can pass on. */
  async gpuTest(_args, { progress, signal }) {
    const card = await nvidiaStatus(gpuDir); if (!card || card.problem) throw new Error(card?.problem || 'No NVIDIA card was found.');
    const model = await ensureModel(modelDir, 'fast', { signal, onProgress: (p) => progress(p, 'download') }); await ensurePack(gpuDir, { signal, onProgress: (p) => progress(p, 'pack') }); progress(0, 'test');
    const r = await testCard(model, (f, n) => openCuda(gpuDir, f, n, { index: card.index, signal }), { threads: cores(), signal, onProgress: (p) => progress(p, 'test') });
    if (r.ok) trust(gpuDir, card).add(model.parts[0].file);
    const s = (v) => `${v.toFixed(2)} s`, report = [`Bub Leon Mastering card test: ${r.ok ? 'PASSED' : 'FAILED'}`, `Card: ${card.name}, ${card.memory} MB, driver ${card.driver}`, `Windows: ${os.release()}, processor: ${os.cpus()[0]?.model.trim()}`, `Processor: ${s(r.processor)} for 6 s of music`,
      ...(r.segment ? [`Card: ${s(r.segment)} per 7.8 s of music (${r.speed.toFixed(0)}x real time), ${s(r.first)} including start`, `Difference from the processor: ${r.difference.toExponential(1)}`] : []), ...(r.reason ? [`Problem: ${r.reason}`] : []), ...(r.detail ? [`Detail: ${r.detail.slice(0, 1500)}`] : [])].join('\n');
    return { ...r, card: card.name, report };
  },
  modelStatus: async () => ({ models: modelStatus(modelDir), nvidia: await nvidiaStatus(gpuDir) }),
  async split({ track, model, shifts, gpu }, { progress, signal }) {
    const card = gpu ? await nvidiaStatus(gpuDir) : null, useGpu = card && !card.problem;
    const id = `${model}-${shifts}`, dir = path.join(cacheDir, track.key), meta = path.join(dir, `stems-${id}.json`);
    if (fs.existsSync(meta)) { const s = JSON.parse(fs.readFileSync(meta)); for (const x of s.stems) x.wav = path.join(dir, id, x.wav.split(/[\\/]/).pop()); // Stems made by the processor are made again once a card is available.
      if (s.stems.every((x) => fs.existsSync(x.wav)) && !(useGpu && s.device === 'cpu')) { touch(dir); return s; } }
    const files = await ensureModel(modelDir, model, { signal, onProgress: (p) => progress(p, 'download') });
    if (useGpu) await ensurePack(gpuDir, { signal, onProgress: (p) => progress(p, 'pack') });
    progress(0, 'split');
    let src = track.wav; const tmp = path.join(dir, 'model-rate.wav');
    if (track.analysis.fs !== MODEL_RATE) { await decodeTo(track.wav, tmp, MODEL_RATE); src = tmp; }
    const { L, R } = readWav(src); fs.rmSync(tmp, { force: true });
    let device = '', t0 = 0;
    const r = await separate(L, R, files, { shifts, gpu: useGpu ? { open: (f, n) => openCuda(gpuDir, f, n, { index: card.index, signal }), trust: trust(gpuDir, card) } : null, threads: cores(), signal, onDevice: (d) => { if (d !== device || !t0) t0 = Date.now(); device = d; },
      onProgress: (p) => progress(p, 'split', { device, left: (Date.now() - t0) / p * (1 - p) / 1000 }) });
    const out = path.join(dir, id); fs.mkdirSync(out, { recursive: true });
    const stems = r.stems.map(([l, rr], i) => {
      const name = files.sources[i], wav = path.join(out, `${clean(track.name)} - ${name[0].toUpperCase() + name.slice(1)}.wav`);
      writeWav(wav, l, rr, MODEL_RATE, 32); return { name, wav, peaks: overview(l, rr, 900) };
    });
    const result = { model, shifts, device: r.device, card: r.device === 'gpu' ? card.name : null, rate: MODEL_RATE, seconds: L.length / MODEL_RATE, stems }; fs.writeFileSync(meta, JSON.stringify(result)); return { ...result, reason: r.reason };
  },
  /** items: [{ name, parts: [{ wav, gain, pan }] }] – single stems, or several mixed together. */
  async exportMix({ items, dir, format }, { progress, signal }) {
    prepareFolder(dir); const done = items.map((it) => ({ name: it.name, audio: mix(it.parts) }));
    // One common trim keeps the balance between stems when a peak would clip in a fixed-point file.
    let peak = 0; for (const d of done) for (const c of [d.audio.L, d.audio.R]) for (let i = 0; i < c.length; i++) { const v = Math.abs(c[i]); if (v > peak) peak = v; }
    const g = peak > 0.999 && format !== 'wav32' ? 0.999 / peak : 1, files = [];
    for (const [k, d] of done.entries()) {
      if (signal.aborted) throw new Cancelled();
      if (g < 1) for (const c of [d.audio.L, d.audio.R]) for (let i = 0; i < c.length; i++) c[i] *= g;
      files.push(await writeAudio(dir, d.name, d.audio.L, d.audio.R, d.audio.fs, format)); progress((k + 1) / done.length);
    }
    return { files, trimDb: 20 * Math.log10(g) };
  },
  /** Stem balance → a new track that can be mastered. */
  bounce({ parts, name, dir }) {
    prepareFolder(dir);
    const { L, R, fs: rate } = mix(parts), file = freeName(dir, name, 'wav'); writeWav(file, L, R, rate, 32); return { file };
  },
};

function mix(parts) {
  let out = null;
  for (const p of parts) {
    const a = readWav(p.wav), l = p.gain * Math.min(1, 1 - p.pan), r = p.gain * Math.min(1, 1 + p.pan);
    out ??= { fs: a.fs, L: new Float32Array(a.L.length), R: new Float32Array(a.L.length) };
    for (let i = 0; i < a.L.length; i++) { out.L[i] += a.L[i] * l; out.R[i] += a.R[i] * r; }
  }
  if (!out) throw new Error('No stems are audible.'); return out;
}
/** -Infinity does not survive JSON. */
function fix(a) { return a.lufs === null ? { ...a, lufs: -Infinity } : a; }

async function onMessage({ id, method, args, cancel }) {
  if (cancel) { jobs.get(cancel)?.abort(); return; }
  const ctl = new AbortController(); jobs.set(id, ctl); let sent = 0, stage = '';
  const progress = (value, st, extra) => { const t = Date.now(); if (t - sent > 80 || st !== stage) { sent = t; stage = st; send({ id, progress: { value, stage: st, ...extra } }); } };
  try { if (!Object.hasOwn(methods, method)) throw new Error('Unknown job'); send({ id, result: await methods[method](args, { progress, signal: ctl.signal }) }); }
  catch (e) { if (!(e instanceof Cancelled)) console.error(e); send({ id, error: e.code === 'ENOSPC' ? 'Not enough disk space.' : e.message, cancelled: e instanceof Cancelled }); }
  finally { jobs.delete(id); }
}
process.on('message', onMessage); process.on('disconnect', () => process.exit());
send({ ready: true, models: Object.keys(MODELS) });
