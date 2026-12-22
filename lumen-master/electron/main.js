import { app, clipboard, BrowserWindow, dialog, ipcMain, nativeImage, net, protocol, shell, Menu, session } from 'electron';
import fs from 'node:fs';
import path from 'node:path';
import { fork } from 'node:child_process';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { prepareFolder } from '../engine/audio.js';
import { ensureModel } from '../engine/models.js';
import { ensurePack, nvidiaStatus } from '../engine/nvidia.js';

const ROOT = path.join(path.dirname(fileURLToPath(import.meta.url)), '..');
if (process.env.LUMEN_DATA) app.setPath('userData', process.env.LUMEN_DATA); // tests use their own profile
else adoptOldProfile();
const CACHE = path.join(app.getPath('userData'), 'audio-cache'), MODEL_DIR = path.join(app.getPath('userData'), 'models');
const CACHE_LIMIT = 15e9;
const HOME = () => path.join(process.env.LUMEN_DATA || app.getPath('music'), 'Bub Leon Mastering'); // things the user keeps
const AUDIO = ['wav', 'aif', 'aiff', 'flac', 'mp3', 'm4a', 'aac', 'ogg', 'opus', 'wma', 'mp4', 'mov'];

protocol.registerSchemesAsPrivileged([{ scheme: 'app', privileges: { standard: true, secure: true, supportFetchAPI: true, stream: true } }]);
app.commandLine.appendSwitch('autoplay-policy', 'no-user-gesture-required');
app.commandLine.appendSwitch('disable-renderer-backgrounding');
app.commandLine.appendSwitch('disable-component-update'); // no background calls to Google


/** Up to 1.1.3 the app was called Lumen Master: its settings, models and NVIDIA pack move to the new folder. */
function adoptOldProfile() {
  const now = app.getPath('userData'), old = path.join(path.dirname(now), 'Lumen Master');
  if (!fs.existsSync(old) || fs.existsSync(path.join(now, 'Local Storage')) || fs.existsSync(path.join(now, 'models'))) return;
  try {
    if (!fs.existsSync(now)) fs.renameSync(old, now);
    else { for (const f of fs.readdirSync(now)) fs.rmSync(path.join(now, f), { recursive: true, force: true }); fs.rmdirSync(now); fs.renameSync(old, now); }
  } catch { app.setPath('userData', old); } // the old app is still open: use its folder now, move it next time
}

let win = null;
const inside = (dir, file) => { const r = path.relative(dir, path.resolve(file)); return !!r && !r.startsWith('..') && !path.isAbsolute(r); };

// ---- engines -------------------------------------------------------------------------------
const METHODS = { audio: ['import', 'solve', 'exportMaster', 'exportMix', 'bounce'], ai: ['split', 'modelStatus', 'gpuTest'] };
class Engine {
  constructor(name) { this.name = name; this.pending = new Map(); this.proc = null; }
  start() {
    // Plain Node mode, so the engine is the same program in the app and in the tests.
    const proc = this.proc = fork(path.join(ROOT, 'engine', 'worker.js'), [CACHE, MODEL_DIR], { env: { ...process.env, ELECTRON_RUN_AS_NODE: '1' }, serialization: 'advanced', silent: true, windowsHide: true });
    const log = (d) => { try { fs.appendFileSync(path.join(app.getPath('userData'), 'engine.log'), d); } catch { /* logging only */ } };
    proc.stdout?.on('data', log); proc.stderr?.on('data', log);
    proc.on('message', ({ id, progress, result, error, cancelled }) => {
      const p = this.pending.get(id); if (!p) return;
      if (progress) { p.progress(progress); return; }
      this.pending.delete(id); p.done(error !== undefined ? { error, cancelled } : { result });
    });
    proc.on('error', (e) => log(String(e) + '\n'));
    proc.on('exit', (code, signal) => {
      if (this.proc !== proc) return; this.proc = null; log(`engine ${this.name} exited with ${code ?? signal}\n`);
      for (const p of this.pending.values()) p.done({ error: this.name === 'ai' ? 'The stem splitter stopped. This is usually a lack of memory: close other programs and try again.' : 'The audio engine stopped. Try again.' });
      this.pending.clear();
    });
  }
  run(id, method, args, progress) { if (!this.proc) this.start(); return new Promise((done) => { this.pending.set(id, { done, progress }); this.proc.send({ id, method, args }); }); }
  cancel(id) { if (this.pending.has(id)) this.proc?.send({ cancel: id }); }
}
const engines = { audio: new Engine('audio'), ai: new Engine('ai') };

const own = (e) => win && e.senderFrame === win.webContents.mainFrame && e.senderFrame.url.startsWith('app://lumen/');
ipcMain.handle('job', async (e, { job, engine, method, args }) => {
  if (!own(e) || !METHODS[engine]?.includes(method)) return { error: 'Unknown job' };
  const progress = (p) => { if (win && !win.isDestroyed()) { win.webContents.send('progress', job, p); if (method === 'split' || method === 'exportMaster') win.setProgressBar(p.value); } };
  try {
    if (method === 'split' || method === 'gpuTest') { const r = await download(job, method === 'split' ? args : { model: 'fast', gpu: true }, progress); if (r) return r; }
    return await engines[engine].run(job, method, args, progress);
  } finally { if (win && !win.isDestroyed()) win.setProgressBar(-1); }
});
/** Fetches what is missing with Chromium's network stack, which honours the Windows proxy settings. */
const downloads = new Map();
async function download(job, { model, gpu }, progress) {
  const ctl = new AbortController(), root = path.join(MODEL_DIR, 'nvidia'); downloads.set(job, ctl); let sent = 0;
  const options = (stage) => ({ fetchFn: (u, o) => net.fetch(u, o), signal: ctl.signal, onProgress: (value) => { if (Date.now() - sent > 100) { sent = Date.now(); progress({ value, stage }); } } });
  try { await ensureModel(MODEL_DIR, model, options('download')); const card = gpu && await nvidiaStatus(root); if (card && !card.problem) await ensurePack(root, options('pack')); return null; }
  catch (e) { return { error: e.message, cancelled: e.name === 'Cancelled' }; } finally { downloads.delete(job); }
}
ipcMain.on('cancel', (e, job) => { if (!own(e)) return; downloads.get(job)?.abort(); for (const x of Object.values(engines)) x.cancel(job); });
ipcMain.handle('open-files', async (e, multi) => {
  if (!own(e)) return [];
  const r = await dialog.showOpenDialog(win, { properties: multi ? ['openFile', 'multiSelections'] : ['openFile'], filters: [{ name: 'Audio', extensions: AUDIO }, { name: 'All files', extensions: ['*'] }] });
  return r.canceled ? [] : r.filePaths;
});
ipcMain.handle('pick-folder', async (e, current) => {
  if (!own(e)) return null;
  const r = await dialog.showOpenDialog(win, { properties: ['openDirectory', 'createDirectory'], defaultPath: current || app.getPath('music') }); return r.canceled ? null : r.filePaths[0];
});
ipcMain.on('reveal', (e, file) => { if (own(e) && typeof file === 'string' && fs.existsSync(file)) shell.showItemInFolder(path.resolve(file)); });
const folder = (dir) => typeof dir === 'string' && path.isAbsolute(dir) ? path.resolve(dir) : HOME();
const attempt = (e, work) => { try { work(); } catch (x) { e.sender.send('notice', x.message); } };
ipcMain.on('open-folder', (e, dir) => { if (own(e)) attempt(e, () => shell.openPath(prepareFolder(folder(dir)))); });
/** A DAW project keeps pointing at the dragged file, so it gets a permanent copy: the cache is cleaned up. */
function keep(wav, root) {
  const dir = prepareFolder(path.join(folder(root), 'Stems')); const { name } = path.parse(wav);
  for (let i = 1; ; i++) { const f = path.join(dir, name + (i > 1 ? ` (${i})` : '') + '.wav'); if (!fs.existsSync(f)) { fs.copyFileSync(wav, f); return f; } if (sameFile(f, wav)) return f; }
}
function sameFile(a, b) {
  if (fs.statSync(a).size !== fs.statSync(b).size) return false; const x = fs.openSync(a, 'r'), y = fs.openSync(b, 'r'), p = Buffer.alloc(1 << 22), q = Buffer.alloc(1 << 22);
  try { for (;;) { const n = fs.readSync(x, p), m = fs.readSync(y, q); if (n !== m || !p.subarray(0, n).equals(q.subarray(0, m))) return false; if (!n) return true; } } finally { fs.closeSync(x); fs.closeSync(y); }
}
ipcMain.on('drag', (e, wav, dir) => { if (own(e) && inside(CACHE, wav) && fs.existsSync(wav)) attempt(e, () => e.sender.startDrag({ file: keep(wav, dir), icon: nativeImage.createFromPath(path.join(ROOT, 'ui', 'drag.png')) })); });
ipcMain.on('copy', (e, text) => { if (own(e) && typeof text === 'string') clipboard.writeText(text.slice(0, 20000)); });
ipcMain.handle('info', () => ({ version: app.getVersion(), music: HOME(), oldMusic: path.join(path.dirname(HOME()), 'Lumen Master') }));

/** Decoded audio is large: remove the least recently used entries, never the models. */
function trimCache() {
  try {
    const size = (d) => fs.readdirSync(d, { withFileTypes: true }).reduce((a, f) => a + (f.isDirectory() ? size(path.join(d, f.name)) : fs.statSync(path.join(d, f.name)).size), 0);
    const dirs = fs.readdirSync(CACHE, { withFileTypes: true }).filter((d) => d.isDirectory() && d.name !== 'mixes').map((d) => { const p = path.join(CACHE, d.name); return { p, t: fs.statSync(p).mtimeMs, s: size(p) }; }).sort((a, b) => b.t - a.t);
    let sum = 0; for (const d of dirs) { sum += d.s; if (sum > CACHE_LIMIT) fs.rmSync(d.p, { recursive: true, force: true }); }
  } catch { /* first start: no cache yet */ }
}

function createWindow() {
  win = new BrowserWindow({
    width: 1320, height: 860, minWidth: 1080, minHeight: 700, backgroundColor: '#17191c', show: false, title: 'Bub Leon Mastering',
    icon: path.join(ROOT, 'build', 'icon.png'), autoHideMenuBar: true,
    webPreferences: { preload: path.join(ROOT, 'electron', 'preload.cjs'), contextIsolation: true, sandbox: true, nodeIntegration: false, spellcheck: false },
  });
  win.once('ready-to-show', () => win.show()); win.on('closed', () => { win = null; });
  win.webContents.on('will-navigate', (e) => e.preventDefault()); win.webContents.setWindowOpenHandler(() => ({ action: 'deny' }));
  win.loadURL('app://lumen/ui/index.html');
}

if (!app.requestSingleInstanceLock()) app.quit();
else {
  app.on('second-instance', () => { if (win) { if (win.isMinimized()) win.restore(); win.focus(); } });
  app.whenReady().then(() => {
    trimCache(); try { const log = path.join(app.getPath('userData'), 'engine.log'); if (fs.statSync(log).size > 2e6) fs.rmSync(log); } catch { /* no log yet */ } Menu.setApplicationMenu(null);
    session.defaultSession.setSpellCheckerEnabled(false); session.defaultSession.setSpellCheckerLanguages([]);
    session.defaultSession.setPermissionRequestHandler((_w, _p, cb) => cb(false));
    protocol.handle('app', (req) => {
      const u = new URL(req.url), deny = new Response('Not found', { status: 404 });
      if (u.pathname === '/media') { const f = u.searchParams.get('f') || ''; return inside(CACHE, f) ? net.fetch(pathToFileURL(path.resolve(f)).href) : deny; }
      const f = path.join(ROOT, decodeURIComponent(u.pathname));
      return inside(path.join(ROOT, 'ui'), f) || inside(path.join(ROOT, 'dsp'), f) ? net.fetch(pathToFileURL(f).href) : deny;
    });
    createWindow(); app.on('activate', () => { if (!win) createWindow(); });
  });
  app.on('will-quit', () => { for (const x of Object.values(engines)) { const p = x.proc; x.proc = null; p?.kill(); } });
  app.on('window-all-closed', () => app.quit());
}
