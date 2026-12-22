import { VERSIONS, versionSettings, buildConfig, TARGET } from '/dsp/master.js';
import { OCTAVES } from '/dsp/analysis.js';
import { design, responseDb, db2lin } from '/dsp/filters.js';
import { Player, fetchWav } from './player.js';
import { $, el, clock, num, toast, surface, knob } from './widgets.js';

const api = window.lumen, player = new Player();
function stored(key, empty) { try { return JSON.parse(localStorage[key]) ?? empty; } catch { return empty; } }
const css = (n) => getComputedStyle(document.documentElement).getPropertyValue('--' + n).trim();
const state = { tracks: [], current: null, tab: 'master', master: true, match: true, loop: null, info: null, models: {}, model: 'fast', shifts: 1, gpu: localStorage.gpu !== 'off', nvidia: null, busy: null };
const prefs = Object.assign({ format: 'wav24', rate: 0, dir: '', stemFormat: 'wav24', loop: false }, stored('prefs', {}));
const savePrefs = () => { localStorage.prefs = JSON.stringify(prefs); };
async function run(engine, method, args, onProgress, onJob) {
  const { job, promise } = api.run(engine, method, args, onProgress); onJob?.(job); const r = await promise;
  if ('error' in r) throw Object.assign(new Error(r.error), { cancelled: r.cancelled }); return r.result;
}
const cur = () => state.current;
const fail = (e) => { if (!e.cancelled) { console.error(e); toast(e.message, { bad: true }); } };

// ---- render folder ----------------------------------------------------------------------------
/** Masters and stems are written here, dragged stems to its Stems folder and stem mixes to its Mixes folder. */
function showFolder() { const b = $('#render-open'); b.textContent = prefs.dir; b.title = `Open ${prefs.dir}`; $('#render-default').hidden = prefs.dir === state.info.music; }
function setFolder(dir) { prefs.dir = dir; savePrefs(); showFolder(); }
async function changeFolder() { const p = await api.pickFolder(prefs.dir); if (p) setFolder(p); return !!p; }

// ---- tracks ---------------------------------------------------------------------------------
const freshSettings = () => Object.fromEntries(Object.keys(VERSIONS).map((v) => [v, versionSettings(v)]));
function persist() { localStorage.session = JSON.stringify(state.tracks.filter((t) => t.file).map((t) => ({ file: t.file, version: t.version, settings: t.settings, ref: t.ref && { name: t.ref.name, octaves: t.ref.octaves, lufs: t.ref.lufs } }))); }

async function addFiles(files, saved = null) {
  for (const [i, file] of files.entries()) {
    const known = state.tracks.find((t) => t.file === file); if (known) { if (!known.loading) await refresh(known); continue; }
    const t = { file, name: file.split(/[\\/]/).pop().replace(/\.[^.]+$/, ''), version: 'modern', settings: freshSettings(), solved: {}, ref: null, stems: null, loading: true, ...saved?.[i] };
    state.tracks.push(t); renderTracks();
    try {
      const r = await run('audio', 'import', { file }); if (r.analysis.lufs === null) r.analysis.lufs = -Infinity;
      Object.assign(t, r, { loading: false }); if (!state.tracks.includes(t)) continue;
      renderTracks(); if (!cur()) await select(t);
    } catch (e) { state.tracks = state.tracks.filter((x) => x !== t); renderTracks(); toast(`${t.name}: ${e.message}`, { bad: true }); }
  }
  persist();
}
/** The same file again: a mix exported anew from the DAW replaces the old audio and keeps the settings. */
async function refresh(t) {
  try {
    const r = await run('audio', 'import', { file: t.file }); if (r.analysis.lufs === null) r.analysis.lufs = -Infinity; if (!state.tracks.includes(t)) return;
    if (r.key !== t.key) { Object.assign(t, r, { solved: {}, stems: null }); toast(`${t.name} was reloaded. Your settings are kept.`); if (t === cur()) state.current = null; }
    await select(t);
  } catch (e) { fail(e); }
}
function removeTrack(t) {
  const i = state.tracks.indexOf(t); state.tracks.splice(i, 1); persist();
  if (cur() === t) { state.current = null; player.play(false); player.send('load', { tracks: [] }); const n = state.tracks[Math.min(i, state.tracks.length - 1)]; if (n && !n.loading) select(n); }
  renderTracks();
}
function renderTracks() {
  $('#tracks').replaceChildren(...state.tracks.map((t) => el('li', { className: t === cur() ? 'on' : '' },
    el('button', { onclick: () => { if (!t.loading) select(t); } }, el('strong', {}, t.name), el('small', {}, t.loading ? 'Analysing…' : `${clock(t.analysis.duration)}, ${num(t.analysis.lufs)} LUFS`)),
    el('button', { className: 'x', title: 'Remove from list', 'aria-label': 'Remove ' + t.name, onclick: () => removeTrack(t) }, '×'))));
  $('#empty').hidden = !!cur(); $('#work').hidden = !cur(); $('#export-all').hidden = state.tracks.filter((t) => !t.loading).length < 2;
}
let selecting = 0;
async function select(t) {
  if (t === cur()) return; state.current = t; state.loop = null; renderTracks(); renderHeader(); renderVersions(); syncKnobs(); renderRef(); renderStems();
  await loadAudio({ playing: player.state.playing }); solveAll(t);
}
async function loadAudio({ pos = 0, playing = false } = {}) {
  const t = cur(), id = ++selecting, stems = state.tab === 'stems' && t.stems;
  try {
    const audio = await Promise.all((stems ? t.stems.stems.map((s) => s.wav) : [t.wav]).map(fetchWav)); if (id !== selecting) return;
    await player.load(audio[0].rate, audio.map(({ L, R }, i) => ({ L, R, ...(stems ? level(t.stems, i) : { gain: 1, pan: 0 }) })), { pos: Math.round(pos * audio[0].rate), playing });
    state.length = Math.round((stems ? t.stems.seconds : t.analysis.duration) * audio[0].rate);
    applyLoop(); if (!stems) sendConfig(); renderTransport();
  } catch (e) { if (id === selecting) fail(e); }
}
function renderHeader() {
  const t = cur(), a = t.analysis; $('#name').textContent = t.name;
  $('#meta').textContent = `${clock(a.duration)}, ${a.fs / 1000} kHz, ${num(a.lufs)} LUFS, peak ${num(a.truePeak)} dBTP, range ${num(a.range)} LU`;
  $('#notes').replaceChildren(...a.notes.map((n) => el('p', {}, n)));
}

// ---- mastering ------------------------------------------------------------------------------
const settings = (t = cur(), v = t.version) => t.settings[v];
const config = (t = cur(), v = t.version) => buildConfig(t.analysis, settings(t, v), t.ref, t.solved[v]?.gain ?? guess(t, v));
const guess = (t, v) => settings(t, v).loudness + 18;
async function solveOne(t, v) {
  const key = JSON.stringify([settings(t, v), t.ref?.name]); if (t.solved[v]?.key === key) return;
  const r = await run('audio', 'solve', { wav: t.wav, analysis: t.analysis, settings: settings(t, v), reference: t.ref });
  if (JSON.stringify([settings(t, v), t.ref?.name]) !== key) return; // moved on while solving
  t.solved[v] = { key, gain: r.config.gain, lufs: r.lufs ?? -Infinity, reduction: r.reduction };
  if (t === cur()) { renderVersions(); if (v === t.version) sendConfig(); }
}
async function solveAll(t) { try { await solveOne(t, t.version); for (const v of Object.keys(VERSIONS)) if (t === cur()) await solveOne(t, v); } catch (e) { fail(e); } }
let solveTimer;
function changed(key, value) {
  const t = cur(); settings(t)[key] = value; sendConfig(); renderVersions(); clearTimeout(solveTimer); solveTimer = setTimeout(() => { solveAll(t); persist(); }, 220);
}
function sendConfig() {
  const t = cur(); if (!t || state.tab !== 'master') return; const s = t.solved[t.version];
  player.send('config', { config: config() });
  const diff = (s?.lufs ?? settings().loudness) - t.analysis.lufs, on = state.match && Number.isFinite(diff);
  // Level matching only ever turns the louder one down, so it cannot clip.
  player.send('monitor', { master: state.master, originalGain: on ? Math.min(1, db2lin(diff)) : 1, masterGain: on ? Math.min(1, db2lin(-diff)) : 1 });
  drawTone.dirty = true;
}
function renderVersions() {
  const t = cur();
  $('#versions').replaceChildren(...Object.entries(VERSIONS).map(([id, v]) => {
    const s = t.solved[id], short = s && settings(t, id).loudness - s.lufs > 0.5;
    return el('button', { className: 'version' + (id === t.version ? ' on' : ''), role: 'radio', 'aria-checked': id === t.version, title: short ? 'The ceiling keeps this version below its loudness target.' : '', onclick: () => pickVersion(id) },
      el('strong', {}, v.name), el('output', {}, s ? num(s.lufs) : '…', el('small', {}, 'LUFS')), el('span', {}, v.hint));
  }));
}
function pickVersion(id) { const t = cur(); t.version = id; state.master = true; renderVersions(); renderTransport(); syncKnobs(); sendConfig(); solveAll(t); persist(); }

const pct = (v) => `${v}%`, signed = (v) => v > 0 ? '+' + v : num(v, 0);
const KNOBS = {
  level: [['loudness', 'Loudness', 'Integrated loudness of the master', -20, -5, 0.5, (v) => num(v) + ' LUFS'], ['ceiling', 'Ceiling', 'Highest true peak. −1 dBTP survives MP3 and AAC encoding.', -3, 0, 0.1, (v) => num(v) + ' dB']],
  tone: [['bass', 'Bass', 'Weight below 100 Hz', -100, 100, 1, signed, 0], ['presence', 'Presence', 'Clarity around 3 kHz', -100, 100, 1, signed, 0], ['air', 'Air', 'Openness above 10 kHz', -100, 100, 1, signed, 0], ['balance', 'Auto balance', 'How far the tone is moved to the target, or to your reference track', 0, 100, 1, pct]],
  space: [['width', 'Width', 'Stereo width. Below 100% is narrower.', 0, 200, 1, pct, 100], ['monoBass', 'Mono below', 'Bass under this frequency is centred', 0, 250, 5, (v) => v ? v + ' Hz' : 'Off']],
  character: [['smooth', 'De-harsh', 'Tames harsh upper mids and sharp cymbals only when they stick out', 0, 100, 1, pct], ['glue', 'Glue', 'Three-band compression that ties the mix together', 0, 100, 1, pct], ['warmth', 'Warmth', 'Tube-style saturation', 0, 100, 1, pct], ['clip', 'Punch', 'Soft clipping before the limiter: loud drums keep their attack', 0, 100, 1, pct]],
};
const knobs = {};
for (const [g, list] of Object.entries(KNOBS)) for (const [key, label, title, min, max, step, format, origin] of list) {
  knobs[key] = knob({ label, title, min, max, step, format, origin, onInput: (v) => changed(key, v), reset: () => versionSettings(cur().version)[key] }); $(`[data-group="${g}"]`).append(knobs[key].root);
}
function syncKnobs() { for (const [k, n] of Object.entries(knobs)) n.set(settings()[k]); }
$('#reset').onclick = () => { const t = cur(); t.settings[t.version] = versionSettings(t.version); syncKnobs(); sendConfig(); solveAll(t); persist(); };

function renderRef() {
  const t = cur(); $('#goal-name').textContent = t.ref ? 'reference' : 'target';
  $('#ref-box').replaceChildren(...(t.ref ? [el('em', { title: t.ref.name }, t.ref.name), el('button', { className: 'btn small', title: 'Use the loudness of the reference', onclick: () => { const v = Math.max(-20, Math.min(-5, Math.round(t.ref.lufs * 2) / 2)); knobs.loudness.set(v); changed('loudness', v); } }, `Match ${num(t.ref.lufs)} LUFS`), el('button', { className: 'btn small', onclick: () => setRef(null) }, 'Clear')]
    : [el('button', { className: 'btn small', id: 'ref', onclick: async () => { const [f] = await api.openFiles(false); if (f) loadRef(f); } }, 'Match a reference…')]));
}
async function loadRef(file) { const t = cur(); try { toast('Analysing the reference…'); const r = await run('audio', 'import', { file }); if (!Number.isFinite(r.analysis.lufs) || r.analysis.lufs === null) throw new Error('The reference is silent. Choose another file.'); setRef({ name: r.name, octaves: r.analysis.octaves, lufs: r.analysis.lufs, curve: r.analysis.curve }, t); } catch (e) { fail(e); } }
function setRef(ref, t = cur()) { t.ref = ref; for (const v of Object.keys(VERSIONS)) t.settings[v].balance = ref ? 100 : versionSettings(v).balance; if (t === cur()) { renderRef(); syncKnobs(); sendConfig(); solveAll(t); } persist(); }

// ---- transport ------------------------------------------------------------------------------
function renderTransport() {
  const p = player.state.playing; $('#play-icon').setAttribute('d', p ? 'M6 4h4v16H6zM14 4h4v16h-4z' : 'M7 4l13 8-13 8z'); $('#play').setAttribute('aria-label', p ? 'Pause' : 'Play');
  for (const b of document.querySelectorAll('[data-ab]')) b.classList.toggle('on', !!+b.dataset.ab === state.master);
  $('#ab').hidden = $('#match-label').hidden = state.tab !== 'master'; $('#unloop').hidden = !state.loop;
  for (const b of document.querySelectorAll('[data-tab]')) { b.classList.toggle('on', b.dataset.tab === state.tab); b.setAttribute('aria-selected', b.dataset.tab === state.tab); }
  $('#tab-master').hidden = state.tab !== 'master'; $('#tab-stems').hidden = state.tab !== 'stems';
  $('#export').textContent = state.tab === 'master' ? 'Export master' : 'Export stems'; $('#export').disabled = !!state.exporting || (state.tab === 'stems' && !cur()?.stems);
}
const duration = () => state.length && player.rate ? state.length / player.rate : cur()?.analysis.duration || 0;
const now = () => player.rate ? Math.min(duration(), player.state.pos / player.rate) : 0;
const togglePlay = async () => { await player.play(!player.state.playing); renderTransport(); };
const seek = (s) => { const p = Math.round(Math.max(0, Math.min(duration(), s)) * player.rate); player.send('seek', { pos: p }); player.state = { ...player.state, pos: p }; };
const toggleAB = (v = !state.master) => { state.master = v; renderTransport(); sendConfig(); };
function applyLoop() { player.send('loop', { loop: state.loop && state.loop.map((x) => Math.round(x * player.rate)) }); }
$('#play').onclick = togglePlay; $('#unloop').onclick = () => { state.loop = null; applyLoop(); renderTransport(); };
$('#ab').onclick = (e) => { if (e.target.dataset.ab) toggleAB(!!+e.target.dataset.ab); }; $('#match').onchange = (e) => { state.match = e.target.checked; sendConfig(); };
$('#volume').oninput = (e) => player.setVolume((e.target.value / 100) ** 2);
$('.tabs').onclick = async (e) => { const tab = e.target.dataset.tab; if (!tab || tab === state.tab) return; const keep = { pos: now(), playing: player.state.playing }; const reload = !!cur().stems; state.tab = tab; renderTransport(); renderStems(); if (reload) await loadAudio(keep); };
player.addEventListener('ended', () => { player.state = { ...player.state, playing: false, pos: 0 }; renderTransport(); });
player.addEventListener('state', () => { meters.last = player.state; });

function scrub(canvas) {
  let start = null; const at = (e) => { const r = canvas.getBoundingClientRect(); return Math.max(0, Math.min(1, (e.clientX - r.left) / r.width)) * duration(); };
  canvas.addEventListener('pointerdown', (e) => { if (e.button) return; canvas.setPointerCapture(e.pointerId); start = { x: e.clientX, t: at(e), drag: false }; });
  canvas.addEventListener('pointermove', (e) => { if (start && (start.drag ||= Math.abs(e.clientX - start.x) > 5)) state.loop = [start.t, at(e)].sort((a, b) => a - b); });
  canvas.addEventListener('pointerup', (e) => { if (!start) return; if (!start.drag) seek(start.t); else if (state.loop[1] - state.loop[0] < 0.05) state.loop = null; else { applyLoop(); if (now() < state.loop[0] || now() > state.loop[1]) seek(state.loop[0]); } start = null; renderTransport(); });
}
scrub($('#wave'));
addEventListener('keydown', (e) => {
  if (e.target.matches('input:not([type=range]):not([type=checkbox]), select') || $('dialog').open) return; const k = e.key.toLowerCase();
  if (e.ctrlKey && k === 'o') { e.preventDefault(); choose(); return; } if (e.ctrlKey || e.altKey || !cur()) return;
  if (k === ' ') { e.preventDefault(); if (!e.repeat) togglePlay(); } else if (k === 'a' && state.tab === 'master') toggleAB();
  else if ('123'.includes(k) && state.tab === 'master') pickVersion(Object.keys(VERSIONS)[k - 1]); else if (k === 'arrowleft') seek(now() - 5); else if (k === 'arrowright') seek(now() + 5); else if (k === 'home') seek(0);
});
// Space must always mean play, even when a button has the focus.
addEventListener('keyup', (e) => { if (e.key === ' ' && e.target.matches('button, [role=slider]') && !$('dialog').open) e.preventDefault(); });

// ---- drawing --------------------------------------------------------------------------------
const loudest = (peaks) => peaks.reduce((m, v) => Math.max(m, v), 0);
function drawPeaks(canvas, peaks, color, headAt, scale) {
  const s = surface(canvas); if (!s) return; const { g, w, h } = s, n = peaks.length / 2, mid = h / 2, done = headAt * w, W = Math.ceil(w), full = Math.max(scale, 26); // quiet files are drawn larger
  if (state.loop) { g.fillStyle = '#6fb7d626'; const [a, b] = state.loop.map((x) => x / duration() * w); g.fillRect(a, 0, b - a, h); }
  for (let x = 0; x < W; x++) {
    const a = Math.floor(x / w * n), b = Math.max(a + 1, Math.floor((x + 1) / w * n)); let pk = 0, rm = 0; for (let i = a; i < b && i < n; i++) { pk = Math.max(pk, peaks[2 * i]); rm = Math.max(rm, peaks[2 * i + 1]); }
    const played = x < done, p = Math.max(0.5, pk / full * (mid - 3)), r = rm / full * (mid - 3);
    g.globalAlpha = played ? 0.5 : 0.28; g.fillStyle = played ? color : '#c9cbcd'; g.fillRect(x, mid - p, 1, p * 2); g.globalAlpha = played ? 1 : 0.6; g.fillRect(x, mid - r, 1, r * 2);
  }
  g.globalAlpha = 1; g.fillStyle = '#fff'; g.fillRect(Math.round(done), 0, 1, h);
}
const xOf = (f, w) => Math.log(f / 25) / Math.log(20000 / 25) * w;
let smoothSpec = null;
function drawTone() {
  const s = surface($('#tone')); if (!s) return; const { g, w, h } = s, t = cur(), c = config(), fs = t.analysis.fs, top = 4, bottom = -46, y = (db) => (top - db) / (top - bottom) * h;
  g.font = '11px "Segoe UI", sans-serif'; g.fillStyle = '#7d8185'; g.strokeStyle = '#24282c'; g.lineWidth = 1;
  for (const [f, l] of [[50, '50'], [100, '100'], [200, '200'], [500, '500'], [1000, '1k'], [2000, '2k'], [5000, '5k'], [10000, '10k']]) { const x = Math.round(xOf(f, w)) + 0.5; g.beginPath(); g.moveTo(x, 0); g.lineTo(x, h); g.stroke(); g.fillText(l, x + 3, h - 5); }
  const line = (pts, color, dash = [], width = 1.5) => { g.strokeStyle = color; g.setLineDash(dash); g.lineWidth = width; g.beginPath(); pts.forEach(([x, v], i) => i ? g.lineTo(x, y(v)) : g.moveTo(x, y(v))); g.stroke(); g.setLineDash([]); };
  if (player.state.playing) {
    const a = player.analyser, d = drawTone.buf ||= new Float32Array(a.frequencyBinCount); a.getFloatFrequencyData(d); const hz = player.rate / a.fftSize; g.fillStyle = '#e5a74822'; g.beginPath(); g.moveTo(0, h);
    smoothSpec ||= new Float32Array(200).fill(-60);
    for (let i = 0; i < 200; i++) { const f0 = 25 * 800 ** (i / 200), f1 = 25 * 800 ** ((i + 8) / 200); let e = 0; for (let k = Math.floor(f0 / hz); k <= f1 / hz && k < d.length; k++) e += 10 ** (d[k] / 10); smoothSpec[i] += (10 * Math.log10(e + 1e-9) + 12 - smoothSpec[i]) * 0.3; g.lineTo(i / 200 * w, Math.min(h, y(smoothSpec[i]))); }
    g.lineTo(w, h); g.fill();
  }
  const eq = c.eq.map((e) => design(e.type, fs, e.f, e.g, e.q)), mix = t.analysis.curve.map(([f, v]) => [f, v]), post = mix.map(([f, v]) => [f, v + eq.reduce((a, q) => a + responseDb(q, fs, f), 0)]);
  // Octave targets are drawn as sixth-octave levels, like the curves.
  const goal = (t.ref?.octaves || TARGET).map((v, i) => v == null ? null : [OCTAVES[i], v - 10 * Math.log10(6)]).filter(Boolean);
  const avg = (a) => { const m = a.filter(([f]) => f > 100 && f < 5000); return m.reduce((s, p) => s + p[1], 0) / m.length; }, shift = avg(mix) - avg(post), gs = avg(mix) - avg(goal);
  line(goal.map(([f, v]) => [xOf(f, w), v + gs]), css('blue'), [4, 4]); line(mix.map(([f, v]) => [xOf(f, w), v]), css('dim'), [], 1); line(post.map(([f, v]) => [xOf(f, w), v + shift]), css('amber'), [], 2);
}
const meters = { last: null, gr: 0 };
function drawMeters() {
  const m = meters.last, p = player.state.playing; if (!m) return; const live = p && m.short !== undefined; $('#m-short').textContent = live ? num(m.short) : '–'; $('#m-mom').textContent = live ? num(m.momentary) : '–';
  const pk = m.peak > 0 ? 20 * Math.log10(m.peak) : -Infinity; $('#m-peak').textContent = num(pk); $('#m-peak').classList.toggle('over', pk > 0); meters.gr = Math.min((m.gr || 0), meters.gr * 0.9); $('#m-gr').textContent = p && state.master ? num(Math.min(0, meters.gr)) : '–';
  const s = surface($('#bars')); if (!s) return; const { g, w, h } = s, x = (l) => Math.max(0, Math.min(1, (l + 36) / 36)) * w;
  g.fillStyle = css('green'); g.fillRect(0, 0, live ? x(m.momentary) : 0, h); g.fillStyle = css('red'); const r = p && state.master ? Math.min(1, -meters.gr / 12) * w : 0; g.fillRect(w - r, 0, r, h);
  const tx = x(settings().loudness); g.fillStyle = '#fff'; g.fillRect(tx, 0, 2, h);
}
function frame() {
  requestAnimationFrame(frame); const t = cur(); if (!t || document.hidden) return;
  const pos = duration() ? now() / duration() : 0; $('#time').textContent = `${clock(now())} / ${clock(duration())}`;
  const sig = [t.key, pos.toFixed(5), state.loop, innerWidth, innerHeight, state.tab, t.stems?.model].join(); if (sig !== frame.sig) { frame.sig = sig; drawPeaks($('#wave'), t.peaks, css('amber'), pos, loudest(t.peaks)); if (state.tab === 'stems' && t.stems) { const top = Math.max(...t.stems.stems.map((x) => loudest(x.peaks))); for (const [i, c] of document.querySelectorAll('.stem canvas').entries()) drawPeaks(c, t.stems.stems[i].peaks, css(t.stems.stems[i].name), pos, top); } drawTone.dirty = true; }
  if (state.tab === 'master') { if (drawTone.dirty) { drawTone.dirty = false; drawTone(); } drawMeters(); }
}

// ---- stems ----------------------------------------------------------------------------------
const MODEL_TEXT = { fast: ['Fast', 'Drums, bass, vocals, other', 1], best: ['Studio', 'Four specialist networks, one per stem', 4], six: ['Six stems', 'Adds guitar and piano', 1] };
const solo = (s) => s.stems.some((x) => x.solo);
const audible = (s, x) => !x.mute && (!solo(s) || x.solo);
const level = (s, i) => { const x = s.stems[i]; return { gain: audible(s, x) ? db2lin(x.vol ?? 0) : 0, pan: (x.pan ?? 0) / 100 }; };
const sendMix = () => { const s = cur().stems; player.send('mix', { mix: s.stems.map((_, i) => level(s, i)) }); };
const parts = (s, list = s.stems) => list.filter((x) => audible(s, x)).map((x) => ({ wav: x.wav, gain: db2lin(x.vol ?? 0), pan: (x.pan ?? 0) / 100 }));

async function renderStems() {
  const root = $('#tab-stems'), t = cur(); if (!t || state.tab !== 'stems') return;
  if (state.busy) {
    const mine = state.busy.track === t, bar = el('i'), text = el('span', {}, 'Starting…'); state.busy.paint = (p) => {
      bar.style.transform = `scaleX(${p.value})`; const left = p.left > 0 && p.value > 0 ? `, about ${p.left < 90 ? Math.ceil(p.left / 5) * 5 + ' s' : Math.ceil(p.left / 60) + ' min'} left` : '';
      text.textContent = p.stage === 'pack' ? `Installing the NVIDIA pack (once only): ${Math.round(p.value * 100)}%` : p.stage === 'download' ? `Downloading the AI model (once only): ${Math.round(p.value * 100)}%` : p.stage === 'test' ? 'Testing the NVIDIA card…' : `${mine ? 'Splitting' : 'Splitting ' + state.busy.track?.name}: ${Math.round(p.value * 100)}%${left}${p.device === 'gpu' ? `, on ${state.nvidia?.name || 'the graphics card'}` : ''}`;
    }; if (state.busy.progress) state.busy.paint(state.busy.progress);
    root.replaceChildren(el('div', { className: 'panel row' }, text, el('div', { className: 'progress' }, bar), el('button', { className: 'btn', onclick: () => api.cancel(state.busy?.job) }, 'Cancel'))); return;
  }
  if (!t.stems) {
    const mb = (b) => `${Math.round(b / 1e6)} MB`; const r = await run('ai', 'modelStatus', {}).catch(() => ({ models: {} })), m = r.models, nv = state.nvidia = r.nvidia; if (t !== cur() || t.stems || state.busy) return; state.models = m;
    const cards = el('div', { className: 'models', role: 'radiogroup' }, ...Object.entries(MODEL_TEXT).map(([id, [name, hint, cost]]) => el('button', { className: 'version' + (id === state.model ? ' on' : ''), role: 'radio', 'aria-checked': id === state.model, onclick: () => { state.model = id; renderStems(); } },
      el('strong', {}, name), el('span', {}, hint), el('small', {}, (cost > 1 ? `About ${cost}× the time of Fast. ` : '') + (m[id]?.missing ? `Downloads ${mb(m[id].missing)} once.` : 'Ready, works offline.')))));
    const passes = el('select', { onchange: (e) => { state.shifts = +e.target.value; } }, ...[[1, 'Standard'], [2, 'Cleaner, 2× time'], [4, 'Cleanest, 4× time']].map(([v, l]) => el('option', { value: v, selected: v === state.shifts }, l)));
    const gb = (b) => `${num(b / 1e9)} GB`, gpu = !nv ? null : nv.problem ? el('p', { className: 'gpu bad' }, nv.problem)
      : el('label', { className: 'check gpu', title: 'The first result is compared with the processor to make sure it is right.' }, el('input', { type: 'checkbox', id: 'gpu', checked: state.gpu, onchange: (e) => { state.gpu = e.target.checked; localStorage.gpu = state.gpu ? 'on' : 'off'; } }), `Use ${nv.name}${nv.installed ? '' : ` (downloads the NVIDIA pack once, ${gb(nv.bytes)})`}`);
    root.replaceChildren(cards, el('div', { className: 'row' }, el('button', { className: 'btn primary', id: 'split', onclick: split }, 'Split into stems'), el('label', { className: 'check' }, 'Quality', passes), gpu, nv && !nv.problem ? el('button', { className: 'btn small', id: 'gputest', title: 'Splits a few seconds of music on the card and on the processor and compares them', onclick: testCard }, 'Test the card') : null)); return;
  }
  const s = t.stems, only = (names) => { for (const x of s.stems) { x.solo = false; x.mute = names ? !names(x.name) : false; } sendMix(); renderStems(); };
  root.replaceChildren(
    el('div', { className: 'row' }, el('button', { className: 'btn small', onclick: () => only(null) }, 'All stems'), el('button', { className: 'btn small', onclick: () => only((n) => n !== 'vocals') }, 'Instrumental'), el('button', { className: 'btn small', onclick: () => only((n) => n === 'vocals') }, 'Acapella'), el('button', { className: 'btn small', onclick: () => only((n) => n !== 'drums') }, 'Drumless'),
      el('span', { className: 'grow' }), el('button', { className: 'btn small', onclick: async () => { const keep = { pos: now(), playing: player.state.playing }; t.stems = null; renderStems(); renderTransport(); await loadAudio(keep); } }, 'Split again'), el('button', { className: 'btn', id: 'bounce', onclick: bounce }, 'Master this mix')),
    ...s.stems.map((x) => {
      const c = el('canvas'); scrub(c); const row = el('div', { className: 'stem' + (audible(s, x) ? '' : ' off') });
      const toggle = (k, label, title) => el('button', { className: (k === 'solo' ? 'solo ' : '') + (x[k] ? 'on' : ''), title, 'aria-label': `${title} ${x.name}`, 'aria-pressed': !!x[k], onclick: () => { x[k] = !x[k]; sendMix(); renderStems(); } }, label);
      const slider = (k, min, max, step, text) => { const l = el('label', {}, text(x[k] ?? 0)); return el('div', {}, l, el('input', { type: 'range', min, max, step, value: x[k] ?? 0, 'aria-label': `${k === 'vol' ? 'Volume' : 'Pan'} ${x.name}`, oninput: (e) => { x[k] = +e.target.value; l.textContent = text(x[k]); sendMix(); }, ondblclick: (e) => { x[k] = 0; e.target.value = 0; l.textContent = text(0); sendMix(); } })); };
      row.append(el('strong', {}, x.name), el('div', { className: 'ms' }, toggle('mute', 'M', 'Mute'), toggle('solo', 'S', 'Solo')), el('div', { className: 'screen' }, c), slider('vol', -30, 12, 0.5, (v) => `${v > 0 ? '+' : ''}${num(v)} dB`), slider('pan', -100, 100, 1, (v) => v ? `${Math.abs(v)} ${v < 0 ? 'left' : 'right'}` : 'Centre'),
        el('button', { className: 'btn small grip', draggable: true, title: 'Drag this stem into your DAW or a folder', ondragstart: (e) => { e.preventDefault(); api.drag(x.wav, prefs.dir); } }, 'Drag to DAW')); return row;
    }),
    el('p', { className: 'hint' }, `All stems together equal the original. ${s.rate / 1000} kHz, computed on ${s.card || 'the processor'}.`)); frame.sig = '';
}
async function testCard() {
  state.busy = { track: null }; renderStems();
  try {
    const r = await run('ai', 'gpuTest', {}, (p) => { if (state.busy) { state.busy.progress = p; state.busy.paint?.(p); } }, (job) => { state.busy.job = job; }), d = $('#export-dialog'); state.busy = null;
    $('form', d).replaceChildren(el('h2', {}, r.ok ? `${r.card} works` : `${r.card} could not be used`), el('p', {}, r.ok ? `Same stems as the processor, ${num(r.speed)}× faster than real time.` : r.reason), el('pre', { id: 'report' }, r.report),
      el('div', { className: 'actions' }, el('button', { className: 'btn', type: 'button', onclick: () => { api.copy(r.report); toast('The report is copied.'); } }, 'Copy report'), el('button', { className: 'btn primary', value: 'ok' }, 'Close'))); d.showModal();
  } catch (e) { state.busy = null; fail(e); }
  renderStems();
}
async function split() {
  const t = cur(); state.busy = { track: t }; renderStems();
  try {
    const s = await run('ai', 'split', { track: { key: t.key, wav: t.wav, name: t.name, analysis: { fs: t.analysis.fs } }, model: state.model, shifts: state.shifts, gpu: state.gpu }, (p) => { if (state.busy) { state.busy.progress = p; state.busy.paint?.(p); } }, (job) => { state.busy.job = job; });
    t.stems = s; state.busy = null; if (s.reason) toast(`The NVIDIA card could not be used, so the processor did the split. ${s.reason}`, { bad: true });
    if (t === cur()) { renderStems(); if (state.tab === 'stems') await loadAudio({ pos: now(), playing: player.state.playing }); } else toast(`${t.name} is split.`);
  } catch (e) { state.busy = null; fail(e); }
  renderStems(); renderTransport();
}
async function bounce() { const t = cur(); try { const { file } = await run('audio', 'bounce', { parts: parts(t.stems), name: `${t.name} mix`, dir: prefs.dir + '/Mixes' }); await addFiles([file]); const n = state.tracks.find((x) => x.file === file); state.tab = 'master'; await select(n); renderTransport(); } catch (e) { fail(e); } }

// ---- export ---------------------------------------------------------------------------------
const choice = (value, options, onchange) => el('select', { onchange: (e) => onchange(e.target.value) }, ...options.map(([v, l]) => el('option', { value: v, selected: String(v) === String(value) }, l)));
const field = (label, ...c) => el('div', { className: 'field' }, el('span', {}, label), ...c);
const FORMATS = [['wav24', 'WAV 24-bit'], ['wav16', 'WAV 16-bit'], ['wav32', 'WAV 32-bit float'], ['flac24', 'FLAC 24-bit'], ['aiff24', 'AIFF 24-bit'], ['mp3', 'MP3 320 kbit/s']];
function dialog(title, fields, action, go) {
  const d = $('#export-dialog'), path = el('span', { title: prefs.dir }, prefs.dir);
  const folder = field('Folder', el('div', { className: 'folder' }, path, el('button', { type: 'button', className: 'btn small', onclick: async () => { if (await changeFolder()) path.textContent = path.title = prefs.dir; } }, 'Change')));
  $('form', d).replaceChildren(el('h2', {}, title), ...fields, folder, el('div', { className: 'actions' }, el('button', { className: 'btn', value: 'cancel' }, 'Cancel'), el('button', { className: 'btn primary', value: 'ok', autofocus: true, onclick: (e) => { e.preventDefault(); savePrefs(); d.close(); go(); } }, action))); d.showModal();
}
function exportMasters(tracks) {
  let which = 'current';
  dialog(tracks.length > 1 ? `Export ${tracks.length} masters` : 'Export master', [
    field('Versions', choice(which, [['current', tracks.length > 1 ? 'The chosen version of each track' : `${VERSIONS[tracks[0].version].name} only`], ['all', 'Open, Modern and Impact']], (v) => { which = v; })),
    field('Format', choice(prefs.format, FORMATS, (v) => { prefs.format = v; })), field('Sample rate', choice(prefs.rate, [[0, 'Same as the mix'], [44100, '44.1 kHz'], [48000, '48 kHz'], [96000, '96 kHz']], (v) => { prefs.rate = +v; })),
    field('Loops', el('label', { className: 'check', title: 'For loops and samples: the end flows into the start without a click, and the length stays sample-exact.' }, el('input', { type: 'checkbox', checked: prefs.loop, onchange: (e) => { prefs.loop = e.target.checked; } }), 'Keep the loop point seamless')),
  ], 'Export', async () => {
    const jobs = tracks.flatMap((t) => (which === 'all' ? Object.keys(VERSIONS) : [t.version]).map((v) => ({ t, v }))); state.exporting = true; renderTransport(); const b = $('#export'); let last = null, bad = 0, info = '';
    for (const [i, { t, v }] of jobs.entries()) {
      const label = (p) => { b.textContent = `Exporting ${jobs.length > 1 ? `${i + 1} of ${jobs.length}, ` : ''}${Math.round(p * 100)}%`; }; label(0);
      try { const r = await run('audio', 'exportMaster', { track: { key: t.key, file: t.file, wav: t.wav, analysis: t.analysis }, settings: settings(t, v), reference: t.ref, dir: prefs.dir, format: prefs.format, rate: prefs.rate, name: `${t.name} (${VERSIONS[v].name} master)`, loop: prefs.loop }, (p) => label(p.value)); last = r.file; info = `${num(r.lufs)} LUFS, ${num(r.truePeak)} dBTP`; }
      catch (e) { bad++; toast(`${t.name}: ${e.message}`, { bad: true }); }
    }
    state.exporting = false; renderTransport(); if (last) toast(jobs.length === 1 ? `Exported at ${info}.` : `${jobs.length - bad} masters exported.`, { action: ['Show in folder', () => api.reveal(last)] });
  });
}
function exportStems() {
  const t = cur(), s = t.stems; let what = 'each';
  dialog('Export stems', [field('Files', choice(what, [['each', 'Every audible stem, one file each'], ['mix', 'The current mix as one file'], ['both', 'Vocals and instrumental']], (v) => { what = v; })), field('Format', choice(prefs.stemFormat, FORMATS, (v) => { prefs.stemFormat = v; }))], 'Export', async () => {
    const cap = (n) => n[0].toUpperCase() + n.slice(1), pick = (f) => s.stems.filter(f).map((x) => ({ wav: x.wav, gain: db2lin(x.vol ?? 0), pan: (x.pan ?? 0) / 100 }));
    const items = what === 'each' ? s.stems.filter((x) => audible(s, x)).map((x) => ({ name: `${t.name} - ${cap(x.name)}`, parts: parts(s, [x]) })) : what === 'mix' ? [{ name: `${t.name} (stem mix)`, parts: parts(s) }] : [{ name: `${t.name} (acapella)`, parts: pick((x) => x.name === 'vocals') }, { name: `${t.name} (instrumental)`, parts: pick((x) => x.name !== 'vocals') }];
    if (!items.length || !items[0].parts.length) { toast('All stems are muted. Unmute at least one.', { bad: true }); return; }
    state.exporting = true; renderTransport();
    try { const r = await run('audio', 'exportMix', { items, dir: prefs.dir, format: prefs.stemFormat }); toast(`${r.files.length} ${r.files.length === 1 ? 'file' : 'files'} exported.${r.trimDb < -0.05 ? ` All lowered by ${num(-r.trimDb)} dB to avoid clipping.` : ''}`, { action: ['Show in folder', () => api.reveal(r.files[0])] }); } catch (e) { fail(e); }
    state.exporting = false; renderTransport();
  });
}
$('#export').onclick = () => state.tab === 'master' ? exportMasters([cur()]) : exportStems(); $('#export-all').onclick = () => exportMasters(state.tracks.filter((t) => !t.loading));

// ---- start ----------------------------------------------------------------------------------
const choose = async () => addFiles(await api.openFiles(true)); $('#add').onclick = choose; $('#add2').onclick = choose;
let depth = 0; const isFiles = (e) => e.dataTransfer?.types.includes('Files');
addEventListener('dragenter', (e) => { if (isFiles(e)) { depth++; document.body.classList.add('dragging'); } }); addEventListener('dragleave', (e) => { if (isFiles(e) && --depth <= 0) { depth = 0; document.body.classList.remove('dragging'); } });
addEventListener('dragover', (e) => e.preventDefault()); addEventListener('drop', (e) => { e.preventDefault(); depth = 0; document.body.classList.remove('dragging'); addFiles([...e.dataTransfer.files].map(api.pathOf).filter(Boolean)); });
state.info = await api.info(); if (!prefs.dir || prefs.dir === state.info.oldMusic) prefs.dir = state.info.music; showFolder(); api.onNotice((text) => toast(text, { bad: true }));
$('#render-change').onclick = changeFolder; $('#render-open').onclick = () => api.openFolder(prefs.dir); $('#render-default').onclick = () => setFolder(state.info.music);
window.__lumen = { state, player, addFiles, loadRef, prefs }; // used by the UI test
frame(); renderTracks();
const saved = stored('session', []); if (saved.length) addFiles(saved.map((s) => s.file), saved.map(({ file, ...s }) => s));
