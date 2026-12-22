// File I/O: decoding through ffmpeg, 32-bit float WAV cache files, dithered export.
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { createRequire } from 'node:module';

export const FFMPEG = createRequire(import.meta.url)('ffmpeg-static').replace(/app\.asar(?!\.unpacked)/, 'app.asar.unpacked');

export function ffmpeg(args) {
  return new Promise((resolve, reject) => {
    const p = spawn(FFMPEG, ['-hide_banner', '-nostdin', ...args], { windowsHide: true, stdio: ['ignore', 'ignore', 'pipe'] }); let err = '';
    p.stderr.on('data', (d) => { err = (err + d).slice(-12000); }); p.on('error', reject);
    p.on('close', (code) => code === 0 ? resolve(err) : reject(Object.assign(new Error(err.trim().split('\n').pop() || 'ffmpeg failed'), { log: err })));
  });
}

async function probe(file) {
  const log = await ffmpeg(['-i', file]).catch((e) => e.log || ''), m = log.match(/Audio: (\w+).*?, (\d+) Hz, ([^,]+)/);
  if (!m) throw new Error(fs.existsSync(file) ? 'This file has no audio that can be read.' : 'The file is no longer at this location.');
  return { codec: m[1], rate: +m[2], layout: m[3].trim() };
}

/** Decodes anything ffmpeg reads into a stereo 32-bit float WAV. Keeps the sample rate unless told otherwise. */
export async function decodeTo(file, out, rate = 0) {
  const info = await probe(file), target = rate || (info.rate < 32000 ? 44100 : Math.min(info.rate, 192000));
  // FFmpeg builds call it "mono" or "1 channels". Explicit panning keeps a mono file at its original level in both channels.
  const filters = [/^(mono|1 channel)/.test(info.layout) ? 'pan=stereo|c0=c0|c1=c0' : 'aformat=channel_layouts=stereo'];
  if (target !== info.rate) filters.push(`aresample=${target}:filter_size=128:phase_shift=10:cutoff=0.97`);
  await ffmpeg(['-y', '-i', file, '-map', '0:a:0', '-vn', '-af', filters.join(','), '-ar', String(target), '-c:a', 'pcm_f32le', '-f', 'wav', out]);
  return info;
}

/** Reads the float WAV files written by this app, in pieces: long sets are larger than Node reads at once. */
export function readWav(file) {
  const fd = fs.openSync(file, 'r');
  try {
    const length = fs.fstatSync(fd).size, h = Buffer.alloc(24); let p = 12, fmt = null;
    while (p + 8 <= length) {
      fs.readSync(fd, h, 0, 24, p); const id = h.toString('latin1', 0, 4), size = h.readUInt32LE(4), d = p + 8;
      if (id === 'fmt ') fmt = { rate: h.readUInt32LE(12), bits: h.readUInt16LE(22), ch: h.readUInt16LE(10) };
      if (id === 'data') {
        if (fmt?.bits !== 32 || fmt.ch !== 2) throw new Error('Unexpected cache file');
        // Beyond 4 GB the header cannot hold the size; the file length can.
        const n = Math.floor((size >= 0xffffff00 ? length - d : Math.min(size, length - d)) / 8), L = new Float32Array(n), R = new Float32Array(n), B = 1 << 20, buf = Buffer.from(new ArrayBuffer(B * 8)), f = new Float32Array(buf.buffer);
        for (let i = 0; i < n;) { const m = fs.readSync(fd, buf, 0, Math.min(B, n - i) * 8, d + i * 8) >> 3; if (!m) throw new Error('Damaged cache file'); for (let j = 0; j < m; j++) { L[i + j] = f[2 * j]; R[i + j] = f[2 * j + 1]; } i += m; }
        return { fs: fmt.rate, L, R };
      }
      p = d + size + (size & 1);
    }
  } finally { fs.closeSync(fd); }
  throw new Error('Damaged cache file');
}

/** bits: 16, 24 (TPDF dither) or 32 (float). */
export function writeWav(file, L, R, rate, bits) {
  const n = L.length, B = bits / 8, data = n * 2 * B; if (data > 0xfffffff0 - 64) throw new Error('This file would be larger than 4 GB.');
  const h = Buffer.alloc(44); h.write('RIFF', 0, 'latin1'); h.writeUInt32LE(36 + data, 4); h.write('WAVEfmt ', 8, 'latin1'); h.writeUInt32LE(16, 16);
  h.writeUInt16LE(bits === 32 ? 3 : 1, 20); h.writeUInt16LE(2, 22); h.writeUInt32LE(rate, 24); h.writeUInt32LE(rate * 2 * B, 28); h.writeUInt16LE(2 * B, 32); h.writeUInt16LE(bits, 34);
  h.write('data', 36, 'latin1'); h.writeUInt32LE(data, 40);
  const max = 2 ** (bits - 1) - 1, q = (x) => x === 0 ? 0 : Math.max(-max - 1, Math.min(max, Math.round(x * max + Math.random() - Math.random())));
  const fd = fs.openSync(file, 'w'), N = 1 << 20, b = Buffer.allocUnsafe(Math.min(N, Math.max(1, n)) * 2 * B);
  const put = (buf, len) => { for (let o = 0; o < len;) o += fs.writeSync(fd, buf, o, len - o); };
  try {
    put(h, 44);
    for (let s = 0; s < n; s += N) {
      const e = Math.min(n, s + N); let o = 0;
      if (bits === 32) for (let i = s; i < e; i++) { b.writeFloatLE(L[i], o); b.writeFloatLE(R[i], o + 4); o += 8; }
      else for (let i = s; i < e; i++) { b.writeIntLE(q(L[i]), o, B); b.writeIntLE(q(R[i]), o + B, B); o += 2 * B; }
      put(b, o);
    }
  } finally { fs.closeSync(fd); }
}

export const FORMATS = {
  wav16: { ext: 'wav', bits: 16 }, wav24: { ext: 'wav', bits: 24 }, wav32: { ext: 'wav', bits: 32 },
  flac24: { ext: 'flac', bits: 24, codec: ['-c:a', 'flac', '-compression_level', '8'] },
  aiff24: { ext: 'aiff', bits: 24, codec: ['-c:a', 'pcm_s24be'] },
  mp3: { ext: 'mp3', bits: 32, codec: ['-c:a', 'libmp3lame', '-b:a', '320k', '-id3v2_version', '3'] },
};

/** Never overwrites: "Song.wav" becomes "Song (2).wav". */
/** Creates the folder if needed and makes sure it can be written: drives get unplugged, folders get protected. */
export function prepareFolder(dir) {
  try { fs.mkdirSync(dir, { recursive: true }); const t = path.join(dir, `.write-test-${process.pid}-${Date.now()}`); fs.writeFileSync(t, ''); fs.rmSync(t); return dir; }
  catch { throw new Error(`The render folder ${dir} cannot be used. Connect the drive or choose another folder.`); }
}
export function freeName(dir, name, ext) {
  const safe = name.replace(/[<>:"/\\|?*\x00-\x1f]/g, '_').replace(/[. ]+$/, '') || 'Untitled';
  for (let i = 1; ; i++) { const f = path.join(dir, safe + (i > 1 ? ` (${i})` : '') + '.' + ext); if (!fs.existsSync(f)) return f; }
}

export async function writeAudio(dir, name, L, R, rate, format) {
  const f = FORMATS[format]; if (!f) throw new Error('Unknown format');
  fs.mkdirSync(dir, { recursive: true }); const out = freeName(dir, name, f.ext);
  if (!f.codec) { writeWav(out, L, R, rate, f.bits); return out; }
  const tmp = out + '.part.wav';
  try { writeWav(tmp, L, R, rate, f.bits); await ffmpeg(['-y', '-i', tmp, ...f.codec, ...(f.ext === 'mp3' && rate > 48000 ? ['-ar', rate % 44100 ? '48000' : '44100'] : []), out]); }
  catch (e) { fs.rmSync(out, { force: true }); throw e; } finally { fs.rmSync(tmp, { force: true }); }
  return out;
}

/** Waveform overview: [max, rms] pairs as bytes 0..255. */
export function overview(L, R, points = 1600) {
  const n = L.length, out = new Array(points * 2);
  for (let p = 0; p < points; p++) {
    const a = Math.floor(p * n / points), b = Math.max(a + 1, Math.floor((p + 1) * n / points)); let m = 0, s = 0, c = 0; const step = Math.max(1, Math.floor((b - a) / 400));
    for (let i = a; i < b && i < n; i += step) { const x = Math.max(Math.abs(L[i]), Math.abs(R[i])); if (x > m) m = x; s += (L[i] * L[i] + R[i] * R[i]) / 2; c++; }
    out[p * 2] = Math.min(255, Math.round(m * 255)); out[p * 2 + 1] = Math.min(255, Math.round(Math.sqrt(s / Math.max(1, c)) * 255));
  }
  return out;
}
