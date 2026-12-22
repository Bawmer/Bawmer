// Resumable, checksum-verified downloads and a small ZIP reader.
import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import zlib from 'node:zlib';
import { pipeline } from 'node:stream/promises';
import { Cancelled } from './separate.js';

/** item: { file, url, size, sha256 }. onBytes receives increments. */
export async function fetchFile(dir, item, fetchFn, signal, onBytes) {
  const part = path.join(dir, item.file + '.part'), hash = crypto.createHash('sha256'); let have = 0;
  if (fs.existsSync(part)) { have = fs.statSync(part).size; if (have >= item.size) { fs.rmSync(part); have = 0; } }
  let res;
  try { res = await fetchFn(item.url, { signal, headers: have ? { Range: `bytes=${have}-` } : {} }); }
  catch { if (signal?.aborted) throw new Cancelled(); throw new Error('The download could not start. Check the internet connection and try again.'); }
  if (!res.ok) throw new Error(`The download server answered ${res.status}. Try again later.`);
  if (res.status !== 206) have = 0;
  if (have) for await (const c of fs.createReadStream(part)) hash.update(c);
  onBytes(have);
  const fd = fs.openSync(part, have ? 'a' : 'w');
  try { for await (const c of res.body) { if (signal?.aborted) throw new Cancelled(); fs.writeSync(fd, c); hash.update(c); onBytes(c.length); } }
  catch (e) { if (signal?.aborted) throw new Cancelled(); if (e.code === 'ENOSPC') throw new Error('Not enough disk space for the download.'); throw new Error('The download was interrupted. Start again to continue where it stopped.'); }
  finally { fs.closeSync(fd); }
  if (hash.digest('hex') !== item.sha256) { fs.rmSync(part, { force: true }); throw new Error('The downloaded file is damaged. Try again.'); }
  fs.renameSync(part, path.join(dir, item.file));
}

/** Extracts the entries `want(name)` accepts into `dir`, without their folders. */
export async function unzip(file, dir, want) {
  const fd = fs.openSync(file, 'r'), names = [];
  try {
    const size = fs.fstatSync(fd).size, tail = Buffer.alloc(Math.min(size, 66000)); fs.readSync(fd, tail, 0, tail.length, size - tail.length);
    const e = tail.lastIndexOf(Buffer.from('PK\x05\x06', 'latin1')); if (e < 0) throw new Error('Not a ZIP file');
    const count = tail.readUInt16LE(e + 10), cd = Buffer.alloc(tail.readUInt32LE(e + 12)); fs.readSync(fd, cd, 0, cd.length, tail.readUInt32LE(e + 16));
    for (let i = 0, p = 0; i < count; i++) {
      const method = cd.readUInt16LE(p + 10), packed = cd.readUInt32LE(p + 20), full = cd.readUInt32LE(p + 24), n = cd.readUInt16LE(p + 28), at = cd.readUInt32LE(p + 42), name = cd.toString('utf8', p + 46, p + 46 + n);
      p += 46 + n + cd.readUInt16LE(p + 30) + cd.readUInt16LE(p + 32); if (!want(name)) continue;
      const h = Buffer.alloc(30); fs.readSync(fd, h, 0, 30, at); const start = at + 30 + h.readUInt16LE(26) + h.readUInt16LE(28), out = path.join(dir, path.posix.basename(name));
      const src = fs.createReadStream(file, { start, end: start + packed - 1 }), dst = fs.createWriteStream(out);
      if (method === 8) await pipeline(src, zlib.createInflateRaw(), dst); else if (method === 0) await pipeline(src, dst); else throw new Error('Unsupported ZIP entry');
      if (fs.statSync(out).size !== full) throw new Error('Damaged ZIP entry'); names.push(path.basename(out));
    }
  } finally { fs.closeSync(fd); }
  return names;
}
